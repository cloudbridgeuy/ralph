use super::*;
use ralph_core::chat_thinking::{Thought, ThoughtText};
use std::sync::Mutex;

#[derive(Default)]
struct Recording(Mutex<Vec<TurnEvent>>);

impl TurnSink for Recording {
    fn emit(&self, event: TurnEvent) {
        if let Ok(mut events) = self.0.lock() {
            events.push(event);
        }
    }
}

fn config(sink: &Arc<Recording>) -> SpinnerSubprocessConfig {
    SpinnerSubprocessConfig {
        command: Invocation {
            program: "true",
            args: Vec::new(),
            env: Vec::new(),
            cwd: None,
        },
        timeout_secs: None,
        verbose_tools: VerboseToolsConfig::new(),
        show_tools: true,
        terminated: || false,
        sink: sink.clone(),
        gate: None,
        interrupt: None,
        stdin: None,
    }
}

fn readers(lines: &[&str]) -> Result<Readers, Box<dyn std::error::Error>> {
    let (tx, line_rx) = mpsc::channel();
    let (_, stderr_rx) = mpsc::channel();
    for line in lines {
        tx.send(Ok((*line).to_string()))?;
    }
    Ok(Readers {
        line_rx,
        stderr_rx,
        threads: Vec::new(),
    })
}

#[test]
fn claude_thinking_drains_in_order_and_empty_and_silent_stay_quiet(
) -> Result<(), Box<dyn std::error::Error>> {
    let visible = r#"{"type":"assistant","message":{"id":"m","content":[{"type":"thinking","thinking":"private"}]}}"#;
    let empty = r#"{"type":"assistant","message":{"id":"m","content":[{"type":"thinking","thinking":"","signature":"s"}]}}"#;
    let tool = r#"{"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"t","name":"Read","input":{"file_path":"a"}}]}}"#;
    let sink = Arc::new(Recording::default());
    let input = readers(&[empty, visible, tool])?;
    let mut pump = Pump::start(&config(&sink), Display::Shown);
    pump.step(&input, false)?;
    assert_eq!(
        sink.0.lock().map_err(|_| "poisoned")?.as_slice(),
        [TurnEvent::Busy(Wait::Response)]
    );
    pump.finish(&input, 0, true);
    let events = sink.0.lock().map_err(|_| "poisoned")?;
    let thought = ThoughtText::parse("private")
        .map(Thought::Chunk)
        .ok_or("empty")?;
    let start = events
        .iter()
        .position(|event| event == &TurnEvent::Thinking(thought.clone()))
        .ok_or("missing thought")?;
    assert_eq!(
        events.get(start + 1),
        Some(&TurnEvent::Thinking(Thought::End))
    );
    assert!(events
        .iter()
        .skip(start + 2)
        .any(|event| matches!(event, TurnEvent::Blocks(_))));
    drop(events);
    let silent = Arc::new(Recording::default());
    let readers = readers(&[visible])?;
    let mut pump = Pump::start(&config(&silent), Display::Silent);
    pump.step(&readers, false)?;
    pump.finish(&readers, 0, true);
    assert!(silent.0.lock().map_err(|_| "poisoned")?.is_empty());
    Ok(())
}

#[test]
fn acp_usage_update_keeps_thinking_open() -> Result<(), Box<dyn std::error::Error>> {
    let sink = Arc::new(Recording::default());
    let first = Thought::Chunk(ThoughtText::parse("first").ok_or("empty")?);
    let second = Thought::Chunk(ThoughtText::parse("second").ok_or("empty")?);
    let mut pump = Pump::start(&config(&sink), Display::Shown);
    pump.thinking(first.clone());
    let mut stream = ralph_core::worker::AgyStream::default();
    let (events, thought) = stream.chat_update(&serde_json::json!({
        "sessionUpdate": "usage_update",
        "used": 42
    }));
    assert!(thought.is_none());
    assert!(matches!(
        events.as_slice(),
        [StreamEvent::Assistant(assistant)] if assistant.message.content.is_empty()
    ));
    for event in events {
        pump.event(event);
        pump.flush_prose();
    }
    pump.thinking(second.clone());
    let result = pump.finish_events(0);
    assert_eq!(result.stream_result.costs.context_tokens, Some(42));
    let events = sink.0.lock().map_err(|_| "poisoned")?;
    let thoughts: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::Thinking(thought) => Some(thought.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(thoughts, [first, second, Thought::End]);
    Ok(())
}

#[test]
fn acp_thinking_closes_on_cancel_and_drop() -> Result<(), Box<dyn std::error::Error>> {
    let sink = Arc::new(Recording::default());
    let text = ThoughtText::parse("private").ok_or("empty")?;
    let mut pump = Pump::start(&config(&sink), Display::Shown);
    pump.thinking(Thought::Chunk(text));
    pump.finish_events(EXIT_CODE_INTERRUPTED);
    let events = sink.0.lock().map_err(|_| "poisoned")?;
    assert!(events.contains(&TurnEvent::Thinking(Thought::End)));
    drop(events);
    let sink = Arc::new(Recording::default());
    let mut pump = Pump::start(&config(&sink), Display::Shown);
    pump.thinking(Thought::Chunk(
        ThoughtText::parse("private").ok_or("empty")?,
    ));
    drop(pump);
    assert!(sink
        .0
        .lock()
        .map_err(|_| "poisoned")?
        .contains(&TurnEvent::Thinking(Thought::End)));
    Ok(())
}
