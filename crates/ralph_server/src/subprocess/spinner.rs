use super::gate::OutputGate;
use super::timeout::try_wait_child;
use super::types::{
    StreamingSubprocessResult, SubprocessError, DEFAULT_GAP_THRESHOLD_MS, EXIT_CODE_INTERRUPTED,
    EXIT_CODE_KILLED,
};
use super::{default_sigttou_in, kill_process_group, Invocation};
use crate::disk_files::DiskFiles;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_thinking::Thought;
use ralph_core::stream::blocks::{LiveOutput, StreamCollector, StreamProcessorResult};
use ralph_core::stream::blocks::{OutputBlock, VerboseToolsConfig};
use ralph_core::stream::{is_main_assistant_line, result_is_error, StreamEvent};
use ralph_core::turn_event::{TurnEvent, TurnSink, Wait};
use ralph_core::worker::{OneShotStream, PrintStream};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Stdio};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const PRINT_GRACE: Duration = Duration::from_millis(1500);
const GRACE_POLL: Duration = Duration::from_millis(10);
const TICK: Duration = Duration::from_millis(100);
const RESTARTED: &str = "the model started this reply again; the text above is not part of it";

#[cfg(test)]
mod partial_tests;
#[cfg(test)]
mod thinking_tests;

#[derive(Clone)]
pub struct SpinnerSubprocessConfig {
    pub command: Invocation,
    pub timeout_secs: Option<u64>,
    pub verbose_tools: VerboseToolsConfig,
    pub show_tools: bool,
    pub terminated: fn() -> bool,
    pub sink: Arc<dyn TurnSink>,
    pub gate: Option<Arc<OutputGate>>,
    pub interrupt: Option<CancelToken>,
    pub stdin: Option<String>,
}

fn drain_stderr(readers: &Readers, captured: &mut String, sink: Option<&dyn TurnSink>) {
    while let Ok(line) = readers.stderr_rx.try_recv() {
        if let Some(sink) = sink {
            sink.emit(TurnEvent::Stderr(format!("{line}\n")));
        }
        captured.push_str(&line);
        captured.push('\n');
    }
}

pub fn invoke_subprocess_with_spinner_config(
    config: &SpinnerSubprocessConfig,
) -> Result<StreamingSubprocessResult, SubprocessError> {
    run_subprocess_with_spinner(config, Display::Shown, None)
}

pub fn invoke_subprocess_silent(
    config: &SpinnerSubprocessConfig,
    stream: Option<OneShotStream>,
) -> Result<StreamingSubprocessResult, SubprocessError> {
    run_subprocess_with_spinner(config, Display::Silent, stream)
}

pub(super) fn spawn_piped(invocation: &Invocation, stdin: Stdio) -> io::Result<Child> {
    let mut command = invocation.command();
    command
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    default_sigttou_in(&mut command);
    command
        .spawn()
        .map_err(|error| invocation.spawn_error(error))
}

pub(super) struct Readers {
    line_rx: mpsc::Receiver<io::Result<String>>,
    stderr_rx: mpsc::Receiver<String>,
    threads: Vec<thread::JoinHandle<()>>,
}

impl Readers {
    pub(super) fn start(child: &mut Child) -> Result<Readers, SubprocessError> {
        let stdout = child.stdout.take().ok_or_else(|| {
            SubprocessError::OutputCaptureFailed("stdout not captured".to_string())
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            SubprocessError::OutputCaptureFailed("stderr not captured".to_string())
        })?;
        let (stderr_tx, stderr_rx) = mpsc::channel::<String>();
        let stderr_thread = thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if stderr_tx.send(line).is_err() {
                    break;
                }
            }
        });
        let (line_tx, line_rx) = mpsc::channel::<io::Result<String>>();
        let stdout_thread = thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if line_tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Readers {
            line_rx,
            stderr_rx,
            threads: vec![stdout_thread, stderr_thread],
        })
    }

    pub(super) fn take_queued(&self) -> Vec<String> {
        self.line_rx.try_iter().filter_map(Result::ok).collect()
    }

    fn join(&mut self, grace: Option<Duration>) {
        let deadline = grace.map(|grace| Instant::now() + grace);
        self.threads.drain(..).for_each(|handle| {
            while deadline.is_some_and(|deadline| Instant::now() < deadline)
                && !handle.is_finished()
            {
                thread::sleep(GRACE_POLL);
            }
            if deadline.is_none() || handle.is_finished() {
                let _ = handle.join();
            }
        });
    }
}

pub(super) enum Step {
    Pending,
    Result { is_error: bool },
    Closed,
    Control(Box<ralph_core::worker::ClaudeLine>, String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Display {
    Shown,
    Silent,
}

struct Shown {
    sink: Arc<dyn TurnSink>,
    waiting: bool,
    thinking: bool,
    thought_gap: bool,
}

impl Shown {
    fn wait(&mut self, event: TurnEvent) {
        self.sink.emit(event);
        self.waiting = true;
    }

    fn stop(&mut self) {
        if self.waiting {
            self.sink.emit(TurnEvent::Idle);
            self.waiting = false;
        }
    }

    fn show(&mut self, blocks: Vec<OutputBlock>) {
        self.stop();
        self.sink.emit(TurnEvent::Blocks(blocks));
    }

    fn close_thinking(&mut self) {
        if std::mem::take(&mut self.thinking) {
            self.sink.emit(TurnEvent::Thinking(Thought::End));
        }
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        self.close_thinking();
        self.stop();
    }
}

pub struct Pump {
    shown: Option<Shown>,
    collector: StreamCollector,
    stream: Option<OneShotStream>,
    last_output_time: Instant,
    last_tick: Instant,
    stderr: String,
    gate: Option<Arc<OutputGate>>,
    request_at: Option<chrono::DateTime<chrono::Utc>>,
    live_thinking: bool,
}

impl Pump {
    pub fn start(config: &SpinnerSubprocessConfig, display: Display) -> Pump {
        let collector = StreamCollector::new(config.show_tools, config.verbose_tools.clone());
        let shown = (display == Display::Shown).then(|| {
            let mut shown = Shown {
                sink: Arc::clone(&config.sink),
                waiting: false,
                thinking: false,
                thought_gap: false,
            };
            shown.wait(TurnEvent::Busy(Wait::Response));
            shown
        });
        Pump {
            shown,
            collector,
            stream: None,
            last_output_time: Instant::now(),
            last_tick: Instant::now(),
            stderr: String::new(),
            gate: config.gate.clone(),
            request_at: None,
            live_thinking: true,
        }
    }

    fn stop_spinner(&mut self) {
        if let Some(shown) = self.shown.as_mut() {
            shown.stop();
        }
    }

    fn show(&mut self, blocks: Vec<OutputBlock>) {
        if let (false, Some(shown)) = (blocks.is_empty(), self.shown.as_mut()) {
            shown.show(blocks);
            self.last_output_time = Instant::now();
        }
    }

    fn maybe_resume_subagent(&mut self, before: usize) {
        let after = self.collector.pending_subagent_count();
        if after > before {
            if let Some(shown) = self.shown.as_mut() {
                shown.wait(TurnEvent::Resume(Wait::Subagent { count: after }));
            }
        }
    }

    pub fn event(&mut self, event: StreamEvent) {
        if matches!(&event, StreamEvent::Assistant(_)) {
            self.request_at = Some(chrono::Utc::now());
        }
        let before = self.collector.pending_subagent_count();
        let blocks = self.collector.process_event(event, &DiskFiles);
        self.show(blocks);
        self.maybe_resume_subagent(before);
    }

    pub fn thinking(&mut self, thought: Thought) {
        if let Some(shown) = self.shown.as_mut() {
            match thought {
                Thought::Chunk(text) => {
                    shown.thinking = true;
                    shown.thought_gap = true;
                    shown.sink.emit(TurnEvent::Thinking(Thought::Chunk(text)));
                    self.last_output_time = Instant::now();
                }
                Thought::End => shown.close_thinking(),
            }
        }
    }

    pub fn close_thinking(&mut self) {
        if let Some(shown) = self.shown.as_mut() {
            shown.close_thinking();
        }
    }

    fn line(&mut self, line: &str) {
        let output = self.collector.process_live_line(line, &DiskFiles);
        self.show_live(output);
    }

    fn show_live(&mut self, output: Vec<LiveOutput>) {
        for part in output {
            match part {
                LiveOutput::Blocks(blocks) => self.show(blocks),
                LiveOutput::Thinking(thought) if self.live_thinking => self.thinking(thought),
                LiveOutput::Thinking(_) => {}
                LiveOutput::Restarted => {
                    if let Some(shown) = self.shown.as_mut() {
                        shown.stop();
                        shown.sink.emit(TurnEvent::Warning(RESTARTED.into()));
                    }
                }
            }
        }
    }

    fn end_stream(&mut self, failed: bool) -> StreamProcessorResult {
        let empty = StreamCollector::new(false, VerboseToolsConfig::default());
        let collector = std::mem::replace(&mut self.collector, empty);
        let (flushed, result) = collector.finish_live(failed, &DiskFiles);
        self.show_live(flushed);
        result
    }

    pub fn flush_prose(&mut self) {
        let blocks = self.collector.flush_streamed(&DiskFiles);
        self.show(blocks);
    }

    pub fn finish_events(mut self, exit_code: i32) -> StreamingSubprocessResult {
        self.close_thinking();
        self.stop_spinner();
        let stream_result = self.end_stream(exit_code != 0);
        StreamingSubprocessResult {
            exit_code,
            stderr: String::new(),
            stream_result,
            request_at: self.request_at,
            cost_before: None,
            logged_before: None,
        }
    }

    fn print_stream(&self) -> Option<&PrintStream> {
        match &self.stream {
            Some(OneShotStream::Cursor(stream)) => Some(stream),
            _ => None,
        }
    }

    pub fn gate_paused(&self) -> bool {
        self.gate.as_ref().is_some_and(|gate| gate.is_paused())
    }

    pub fn tick_gap(&mut self, paused: bool) {
        if paused {
            self.stop_spinner();
            if let Some(gate) = &self.gate {
                gate.settle();
            }
            return;
        }
        let gap_threshold = Duration::from_millis(DEFAULT_GAP_THRESHOLD_MS);
        let gap = self.last_output_time.elapsed() >= gap_threshold;
        let pending_tools = self.collector.pending_tool_count();
        let pending_subagents = self.collector.pending_subagent_count();
        if let Some(shown) = self.shown.as_mut() {
            if (!shown.waiting || shown.thought_gap) && gap {
                shown.thought_gap = false;
                shown.wait(TurnEvent::Resume(Wait::after_gap(
                    pending_tools,
                    pending_subagents,
                )));
            }
        }
    }

    fn tick(&mut self, readers: &Readers, paused: bool) {
        self.last_tick = Instant::now();
        let sink = self.shown.as_ref().map(|shown| shown.sink.as_ref());
        drain_stderr(readers, &mut self.stderr, sink);
        self.tick_gap(paused);
    }

    pub(super) fn step(
        &mut self,
        readers: &Readers,
        paused: bool,
    ) -> Result<Step, SubprocessError> {
        if paused {
            self.stop_spinner();
            if let Some(gate) = &self.gate {
                gate.settle();
            }
        }
        match readers.line_rx.recv_timeout(TICK) {
            Ok(Ok(line)) => {
                if let Some(stream) = self.stream.as_mut() {
                    stream.observe(&line);
                    return Ok(Step::Pending);
                }
                if let control @ (ralph_core::worker::ClaudeLine::Permission(_)
                | ralph_core::worker::ClaudeLine::Malformed
                | ralph_core::worker::ClaudeLine::Cancel(_)) =
                    ralph_core::worker::decode_line(&line)
                {
                    self.close_thinking();
                    return Ok(Step::Control(Box::new(control), line));
                }
                if is_main_assistant_line(&line) {
                    self.request_at = Some(chrono::Utc::now());
                }
                let before = self.collector.pending_subagent_count();
                self.line(&line);
                self.maybe_resume_subagent(before);
                if let Some(is_error) = result_is_error(&line) {
                    return Ok(Step::Result { is_error });
                }
                if self.last_tick.elapsed() >= TICK {
                    self.tick(readers, paused);
                }
                Ok(Step::Pending)
            }
            Ok(Err(e)) => {
                if let Some(stream) = self.stream.as_mut() {
                    stream.observe("invalid stdout frame");
                    return Ok(Step::Pending);
                }
                self.stop_spinner();
                Err(SubprocessError::OutputCaptureFailed(format!(
                    "Failed to read stdout: {}",
                    e
                )))
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.tick(readers, paused);
                Ok(Step::Pending)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Ok(Step::Closed),
        }
    }

    pub(super) fn finish(
        mut self,
        readers: &Readers,
        exit_code: i32,
        show_stderr: bool,
    ) -> StreamingSubprocessResult {
        self.close_thinking();
        self.stop_spinner();
        if let Some(stream) = self.stream.as_mut() {
            for line in readers.line_rx.try_iter() {
                stream.observe(line.as_deref().unwrap_or("invalid stdout frame"));
            }
        }
        for line in readers.take_queued() {
            self.line(&line);
        }
        self.close_thinking();
        let sink = self.shown.as_ref().map(|shown| shown.sink.as_ref());
        drain_stderr(readers, &mut self.stderr, sink.filter(|_| show_stderr));
        let stream_result = self.end_stream(exit_code != 0);
        let (stream_result, diagnostic) = match self.stream.take() {
            Some(stream) => stream.finish(),
            None => (stream_result, None),
        };
        if let Some(message) = diagnostic.as_ref() {
            if !self.stderr.is_empty() && !self.stderr.ends_with('\n') {
                self.stderr.push('\n');
            }
            self.stderr.push_str(message);
        }
        StreamingSubprocessResult {
            exit_code: if exit_code == 0 && diagnostic.is_some() {
                1
            } else {
                exit_code
            },
            stderr: self.stderr,
            stream_result,
            request_at: self.request_at,
            cost_before: None,
            logged_before: None,
        }
    }
}

type PromptWrite = thread::Result<io::Result<()>>;

fn prompt_write_warning(outcome: &PromptWrite) -> Option<String> {
    match outcome {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(format!(
            "claude stopped reading before the whole prompt was sent (short write): {error}"
        )),
        Err(_) => Some(
            "the prompt writer thread panicked; claude may have received a short prompt"
                .to_string(),
        ),
    }
}

fn report_prompt_write(writer: Option<thread::JoinHandle<io::Result<()>>>) {
    if let Some(message) = writer.and_then(|handle| prompt_write_warning(&handle.join())) {
        crate::warn::warn(message);
    }
}

fn run_subprocess_with_spinner(
    config: &SpinnerSubprocessConfig,
    display: Display,
    stream: Option<OneShotStream>,
) -> Result<StreamingSubprocessResult, SubprocessError> {
    let stdin = match config.stdin {
        Some(_) => Stdio::piped(),
        None => Stdio::null(),
    };
    let mut child = spawn_piped(&config.command, stdin)?;
    let writer = match (config.stdin.clone(), child.stdin.take()) {
        (Some(text), Some(mut pipe)) => {
            Some(thread::spawn(move || pipe.write_all(text.as_bytes())))
        }
        _ => None,
    };
    let mut readers = Readers::start(&mut child)?;
    let mut pump = Pump::start(config, display);
    pump.live_thinking = false;
    pump.stream = stream;
    let grace = pump.print_stream().map(|_| PRINT_GRACE);
    let start = Instant::now();
    let mut ended_at: Option<Instant> = None;

    loop {
        if let Some(status) = try_wait_child(&mut child)? {
            let exit_code = status.code().ok_or(SubprocessError::Signaled)?;
            readers.join(grace);
            report_prompt_write(writer);
            return Ok(pump.finish(&readers, exit_code, true));
        }

        if let Some(timeout_secs) = config
            .timeout_secs
            .filter(|secs| start.elapsed() >= Duration::from_secs(*secs))
        {
            pump.stop_spinner();
            kill_process_group(&mut child);
            readers.join(grace);
            return Err(SubprocessError::Timeout {
                timeout_secs,
                partial_result: Box::new(pump.finish(&readers, EXIT_CODE_KILLED, false)),
            });
        }

        let interrupted = config
            .interrupt
            .as_ref()
            .is_some_and(CancelToken::is_cancelled)
            || (config.terminated)();
        if interrupted {
            pump.stop_spinner();
            kill_process_group(&mut child);
            readers.join(grace);
            return Err(SubprocessError::Interrupted {
                partial_result: Box::new(pump.finish(&readers, EXIT_CODE_INTERRUPTED, false)),
            });
        }

        if pump.print_stream().is_some_and(PrintStream::ended)
            && ended_at.get_or_insert_with(Instant::now).elapsed() >= PRINT_GRACE
        {
            kill_process_group(&mut child);
            readers.join(grace);
            return Ok(pump.finish(&readers, 0, true));
        }

        pump.step(&readers, pump.gate_paused())?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::turn_event::{TurnEvent, TurnSink, Wait};
    use std::sync::Mutex;

    #[derive(Default)]
    struct Recording(Mutex<Vec<TurnEvent>>);

    impl TurnSink for Recording {
        fn emit(&self, event: TurnEvent) {
            self.0.lock().unwrap().push(event);
        }
    }

    impl Recording {
        fn events(&self) -> Vec<TurnEvent> {
            self.0.lock().unwrap().clone()
        }
    }

    const HELLO: &str = r#"{"type":"assistant","message":{"id":"msg-1","content":[{"type":"text","text":"Hello, world!"}]}}"#;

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
            show_tools: false,
            terminated: || false,
            sink: Arc::clone(sink) as Arc<dyn TurnSink>,
            gate: None,
            interrupt: None,
            stdin: None,
        }
    }

    struct Feed {
        _lines: mpsc::Sender<io::Result<String>>,
        _stderr: mpsc::Sender<String>,
    }

    fn feed(lines: &[&str], stderr: &[&str]) -> (Readers, Feed) {
        let (line_tx, line_rx) = mpsc::channel();
        let (stderr_tx, stderr_rx) = mpsc::channel();
        lines
            .iter()
            .for_each(|line| line_tx.send(Ok(line.to_string())).unwrap());
        stderr
            .iter()
            .for_each(|line| stderr_tx.send(line.to_string()).unwrap());
        let readers = Readers {
            line_rx,
            stderr_rx,
            threads: Vec::new(),
        };
        (
            readers,
            Feed {
                _lines: line_tx,
                _stderr: stderr_tx,
            },
        )
    }

    #[test]
    fn a_permission_request_reaches_the_session() {
        let sink = Arc::new(Recording::default());
        let (readers, _feed) = feed(
            &[
                r#"{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"mcp__mcptools__execute","input":{"code":"read"}}}"#,
            ],
            &[],
        );
        let mut pump = Pump::start(&config(&sink), Display::Silent);
        let Step::Control(control, line) = pump.step(&readers, false).unwrap() else {
            panic!("permission frame was not forwarded");
        };
        assert!(matches!(
            *control,
            ralph_core::worker::ClaudeLine::Permission(_)
        ));
        let reply = super::super::session::control_reply(*control, &line, false, None)
            .unwrap()
            .unwrap();
        let response: serde_json::Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(response["response"]["request_id"], "r1");
        assert_eq!(response["response"]["response"]["behavior"], "allow");
        assert_eq!(
            response["response"]["response"]["updatedInput"],
            serde_json::json!({"code":"read"})
        );
    }

    const CURSOR_OK: &str = r#"{"type":"result","is_error":false,"result":"ok"}"#;
    const CURSOR_OUTAGE: &str =
        r#"{"type":"result","is_error":true,"result":"API Error: 529 overloaded"}"#;

    fn cursor_run(
        script: &str,
        timeout_secs: u64,
    ) -> Result<StreamingSubprocessResult, SubprocessError> {
        let mut config = config(&Arc::new(Recording::default()));
        config.command.program = "sh";
        config.command.args = vec!["-c".into(), script.into()];
        config.timeout_secs = Some(timeout_secs);
        let stream = PrintStream::new("auto");
        invoke_subprocess_silent(&config, Some(OneShotStream::Cursor(stream)))
    }

    #[test]
    fn a_cursor_outage_result_is_retried_as_an_outage() {
        let runs = std::cell::Cell::new(0);
        let last = crate::backoff::retry_on_outage(
            "test",
            || {
                runs.set(runs.get() + 1);
                let script = if runs.get() == 1 {
                    format!("echo '{CURSOR_OUTAGE}'")
                } else {
                    format!("echo '{CURSOR_OK}'")
                };
                crate::backoff::attempt_from(cursor_run(&script, 20))
            },
            |_| true,
        );
        assert_eq!(runs.get(), 2);
        let shot = last.unwrap().stream_result.print.unwrap();
        assert_eq!(shot.text.as_deref(), Some("ok"));
    }

    #[test]
    fn a_cursor_run_that_hangs_times_out() {
        assert!(matches!(
            cursor_run("exec sleep 30", 1),
            Err(SubprocessError::Timeout { .. })
        ));
    }

    #[test]
    fn a_cursor_result_ends_the_run_when_the_output_stays_open() {
        for script in [
            format!("echo '{CURSOR_OK}'; sleep 12"),
            format!("echo '{CURSOR_OK}'; sleep 12 & exit 0"),
        ] {
            let start = Instant::now();
            let done = cursor_run(&script, 20).unwrap();
            assert_eq!(done.exit_code, 0);
            assert!(start.elapsed() < Duration::from_secs(8), "{script}");
        }
    }

    #[test]
    fn a_shown_pump_waits_then_stops_the_spinner_before_its_output() {
        let sink = Arc::new(Recording::default());
        let (readers, _feed) = feed(&[HELLO], &[]);
        let mut pump = Pump::start(&config(&sink), Display::Shown);
        pump.step(&readers, false).unwrap();
        pump.finish(&readers, 0, true);
        let events = sink.events();
        assert_eq!(events.first(), Some(&TurnEvent::Busy(Wait::Response)));
        let output = events
            .iter()
            .position(|event| matches!(event, TurnEvent::Blocks(blocks) if blocks.iter().any(|block| matches!(block, OutputBlock::Text(text) if text.chunk.content.contains("Hello")))))
            .expect("a Blocks event");
        let idle = events.iter().position(|event| *event == TurnEvent::Idle);
        assert!(idle.is_some_and(|idle| idle < output), "{events:?}");
    }

    #[test]
    fn a_shown_pump_passes_stderr_lines_to_the_sink() {
        let sink = Arc::new(Recording::default());
        let (readers, _feed) = feed(&[], &["oops"]);
        let mut pump = Pump::start(&config(&sink), Display::Shown);
        pump.step(&readers, false).unwrap();
        assert_eq!(
            sink.events(),
            vec![
                TurnEvent::Busy(Wait::Response),
                TurnEvent::Stderr("oops\n".to_string())
            ]
        );
    }

    #[test]
    fn pump_event_counts_tools_and_finishes_without_readers() {
        use ralph_core::stream::{
            AssistantEvent, AssistantMessage, BuiltinTool, ContentBlock, ResultEvent,
            ResultSubtype, TerminalReason, ToolCallId, ToolName, ToolOutcome, ToolOutput,
            ToolResult, UserEvent, UserMessage,
        };
        let assistant = |content| {
            StreamEvent::Assistant(AssistantEvent {
                message: AssistantMessage {
                    id: None,
                    content: vec![content],
                    model: None,
                    stop_reason: None,
                    usage: None,
                },
            })
        };
        let sink = Arc::new(Recording::default());
        let mut pump = Pump::start(&config(&sink), Display::Shown);
        pump.event(assistant(ContentBlock::ToolUse {
            id: ToolCallId::parse("t1").unwrap(),
            name: ToolName::Builtin(BuiltinTool::Read),
            input: serde_json::json!({}),
        }));
        assert_eq!(pump.collector.pending_tool_count(), 1);
        assert!(pump.request_at.is_some());
        pump.event(StreamEvent::User(UserEvent {
            message: UserMessage {
                id: None,
                content: vec![ToolResult::visible(
                    ToolCallId::parse("t1"),
                    ToolOutcome::Ok,
                    ToolOutput::new("ok"),
                )],
            },
        }));
        assert_eq!(pump.collector.pending_tool_count(), 0);
        pump.event(assistant(ContentBlock::Text {
            text: "done\n".into(),
        }));
        pump.event(StreamEvent::Result(ResultEvent {
            subtype: Some(ResultSubtype::Success),
            total_cost_usd: None,
            cost_usd: None,
            duration_ms: None,
            duration_api_ms: None,
            usage: None,
            session_id: None,
            num_turns: None,
            result: None,
            terminal_reason: Some(TerminalReason::EndTurn),
            model_usage: Default::default(),
        }));
        let result = pump.finish_events(0);
        assert_eq!(result.exit_code, 0);
        assert!(result.stderr.is_empty());
        assert_eq!(
            result.stream_result.costs.terminal_reason,
            Some(TerminalReason::EndTurn)
        );
        assert!(sink
            .events()
            .iter()
            .any(|event| matches!(event, TurnEvent::Blocks(_))));
    }

    #[test]
    fn a_silent_pump_emits_nothing() {
        let sink = Arc::new(Recording::default());
        let (readers, _feed) = feed(&[HELLO], &["oops"]);
        let mut pump = Pump::start(&config(&sink), Display::Silent);
        pump.step(&readers, false).unwrap();
        pump.finish(&readers, 0, true);
        assert_eq!(sink.events(), Vec::new());
    }

    #[test]
    fn the_pump_shows_tools_as_the_client_says() {
        let sink = Arc::new(Recording::default());
        [true, false].into_iter().for_each(|show_tools| {
            let pump = Pump::start(
                &SpinnerSubprocessConfig {
                    show_tools,
                    ..config(&sink)
                },
                Display::Silent,
            );
            assert_eq!(pump.collector.is_showing_tool_invocations(), show_tools);
        });
    }

    #[test]
    fn dropping_a_waiting_pump_stops_the_spinner() {
        let sink = Arc::new(Recording::default());
        drop(Pump::start(&config(&sink), Display::Shown));
        assert_eq!(
            sink.events(),
            vec![TurnEvent::Busy(Wait::Response), TurnEvent::Idle]
        );
    }

    fn failed(kind: io::ErrorKind) -> PromptWrite {
        Ok(Err(io::Error::from(kind)))
    }

    #[test]
    fn complete_write_has_no_warning() {
        assert_eq!(prompt_write_warning(&Ok(Ok(()))), None);
    }

    #[test]
    fn broken_pipe_warns_of_a_short_write() {
        let message = prompt_write_warning(&failed(io::ErrorKind::BrokenPipe)).unwrap();
        assert!(message.contains("short write"), "{message}");
        assert!(message.contains("broken pipe"), "{message}");
    }

    #[test]
    fn other_io_error_warns_with_its_text() {
        let message = prompt_write_warning(&failed(io::ErrorKind::PermissionDenied)).unwrap();
        assert!(message.contains("permission denied"), "{message}");
    }

    #[test]
    fn writer_panic_warns_without_panicking() {
        let panicked: PromptWrite = thread::spawn(|| -> io::Result<()> { panic!("boom") }).join();
        let message = prompt_write_warning(&panicked).unwrap();
        assert!(message.contains("panicked"), "{message}");
    }

    #[test]
    fn pump_resumes_with_subagent_wait_and_ticks_gap() {
        let sink = Arc::new(Recording::default());
        let mut cfg = config(&sink);
        cfg.show_tools = true;
        let mut pump = Pump::start(&cfg, Display::Shown);
        let spawn_a = r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"a1","name":"Agent","input":{"subagent_type":"evidence-collector","description":"Inspect"}}]}}"#;
        let spawn_b = r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"tool_use","id":"a2","name":"Agent","input":{"subagent_type":"reviser","description":"Check"}}]}}"#;
        let (readers, _feed) = feed(&[spawn_a, spawn_b], &[]);
        pump.step(&readers, false).unwrap();
        pump.step(&readers, false).unwrap();
        assert!(sink
            .events()
            .contains(&TurnEvent::Resume(Wait::Subagent { count: 1 })));
        assert!(sink
            .events()
            .contains(&TurnEvent::Resume(Wait::Subagent { count: 2 })));
        pump.stop_spinner();
        pump.last_output_time =
            Instant::now() - Duration::from_millis(DEFAULT_GAP_THRESHOLD_MS + 50);
        pump.tick_gap(false);
        assert_eq!(
            sink.events().last(),
            Some(&TurnEvent::Resume(Wait::Subagent { count: 2 }))
        );
    }
}
