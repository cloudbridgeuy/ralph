use super::*;
use crate::backoff::{attempt_from, Attempt};
use ralph_core::retry::{classify, FailureInput, FailureKind};
use ralph_core::stream::blocks::extract_response_text;
use serde_json::json;
use std::sync::Mutex;

#[derive(Default)]
struct Recording(Mutex<Vec<TurnEvent>>);

impl TurnSink for Recording {
    fn emit(&self, event: TurnEvent) {
        self.0.lock().unwrap().push(event);
    }
}

impl Recording {
    fn has(&self, wanted: impl Fn(&TurnEvent) -> bool) -> bool {
        self.0.lock().unwrap().iter().any(wanted)
    }
}

fn start(id: &str) -> String {
    json!({"type": "stream_event", "event": {"type": "message_start", "message": {"id": id}}})
        .to_string()
}

fn delta(text: &str) -> String {
    let delta = json!({"type": "text_delta", "text": text});
    json!({"type": "stream_event", "event": {"type": "content_block_delta", "delta": delta}})
        .to_string()
}

fn said(id: &str, text: &str) -> String {
    let content = json!([{"type": "thinking", "thinking": "hm"}, {"type": "text", "text": text}]);
    json!({"type": "assistant", "message": {"id": id, "content": content}}).to_string()
}

fn pump(sink: &Arc<Recording>) -> Pump {
    let config = SpinnerSubprocessConfig {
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
        sink: Arc::clone(sink) as Arc<dyn TurnSink>,
        gate: None,
        interrupt: None,
        stdin: None,
    };
    Pump::start(&config, Display::Shown)
}

fn readers(lines: &[String], stderr: &[&str]) -> Readers {
    let (line_tx, line_rx) = mpsc::channel();
    let (stderr_tx, stderr_rx) = mpsc::channel();
    for line in lines {
        line_tx.send(Ok(line.clone())).unwrap();
    }
    for line in stderr {
        stderr_tx.send((*line).to_string()).unwrap();
    }
    Readers {
        line_rx,
        stderr_rx,
        threads: Vec::new(),
    }
}

fn step_slowly(pump: &mut Pump, readers: &Readers, lines: usize) {
    for _ in 0..lines {
        pump.step(readers, false).unwrap();
        thread::sleep(Duration::from_millis(10));
    }
}

fn dropped_run() -> Vec<String> {
    vec![start("m1"), delta("One.\n\nT"), said("m2", "Other.")]
}

#[test]
fn a_restarted_reply_warns_with_and_without_live_thinking() {
    for live_thinking in [true, false] {
        let sink = Arc::new(Recording::default());
        let mut pump = pump(&sink);
        pump.live_thinking = live_thinking;
        pump.finish(&readers(&dropped_run(), &[]), 0, true);
        let events = sink.0.lock().unwrap();
        let warning = events.iter().position(|event| {
            matches!(event, TurnEvent::Warning(text) if text
                == "the model started this reply again; the text above is not part of it")
        });
        let last_blocks = events
            .iter()
            .rposition(|event| matches!(event, TurnEvent::Blocks(_)));
        assert!(warning.is_some() && warning < last_blocks, "{events:?}");
        let thought = events
            .iter()
            .any(|event| matches!(event, TurnEvent::Thinking(_)));
        assert_eq!(thought, live_thinking);
    }
}

#[test]
fn a_restart_found_at_the_end_of_the_run_warns() {
    let sink = Arc::new(Recording::default());
    let lines = [start("m1"), delta("One.\n\nT"), start("m2"), delta("Other")];
    pump(&sink).finish(&readers(&lines, &[]), 1, true);
    assert!(sink.has(|event| matches!(event, TurnEvent::Warning(_))));
}

#[test]
fn stderr_shows_while_deltas_keep_arriving() {
    let sink = Arc::new(Recording::default());
    let lines: Vec<String> = (0..30).map(|_| delta("word ")).collect();
    let readers = readers(&lines, &["oops"]);
    step_slowly(&mut pump(&sink), &readers, lines.len());
    assert!(sink.has(|event| *event == TurnEvent::Stderr("oops\n".into())));
}

#[test]
fn the_spinner_comes_back_while_deltas_keep_arriving() {
    let sink = Arc::new(Recording::default());
    let mut lines = vec![start("m1"), delta("One.\n\nT")];
    lines.extend((0..70).map(|_| delta("word ")));
    let readers = readers(&lines, &[]);
    step_slowly(&mut pump(&sink), &readers, lines.len());
    assert!(sink.has(|event| matches!(event, TurnEvent::Resume(_))));
}

#[test]
fn unconfirmed_text_of_a_failed_turn_is_read_for_outage_words() {
    for (text, kind) in [
        ("One.\n\nIt said overloaded", FailureKind::Outage),
        ("One.\n\nTwo", FailureKind::Refusal),
    ] {
        let sink = Arc::new(Recording::default());
        let lines = [start("m1"), delta(text)];
        let result = pump(&sink).finish(&readers(&lines, &[]), 1, true);
        let Attempt::Failed(_, failure) = attempt_from(Ok(result)) else {
            panic!("exit code 1 is a failure");
        };
        let found = classify(&FailureInput {
            timed_out: failure.timed_out,
            exit_code: failure.exit_code,
            text: &failure.text,
        });
        assert_eq!(found, kind, "{text:?}");
    }
}

#[test]
fn unconfirmed_text_of_a_run_that_exits_0_is_not_a_reply() {
    let sink = Arc::new(Recording::default());
    let lines = [start("m1"), delta("One.\n\nTwo")];
    let result = pump(&sink).finish(&readers(&lines, &[]), 0, true);
    assert_eq!(
        extract_response_text(&result.stream_result.output_blocks),
        None
    );
}
