use super::send_it::fill_prompt;
use crate::chat::editor::open_in_editor;
use crate::chat::prompt::screen_columns;
use crate::chat::queue::Queue;
use crate::chat::schedule::Keyboard;
use crate::chat::term_loop::run_turn;
use crate::highlight::ThemeConfig;
use crate::inbox_alert;
use crate::signal;
use crate::turn_sink::TerminalSink;
use chrono::DateTime;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_answer::{AnswerArgs, CHAT_TARGET};
use ralph_core::chat_memory::Trigger;
use ralph_core::chat_status::{route_input, EmptySubmit, Route, Status};
use ralph_core::chat_switch::SwitchRequest;
use ralph_core::chat_thread::{ThreadId, ThreadLabel, ThreadRef};
use ralph_core::chat_thread_cmd::ThreadOp;
use ralph_core::inbox_alert::{inbox_alert, AlertConfig};
use ralph_core::program_resume::Departure;
use ralph_core::program_status::{Phase, State};
use ralph_core::sanitize::strip_controls;
use ralph_core::stream::blocks::{truncate_string, OutputBlock};
use ralph_core::turn_event::{TurnEvent, TurnSink};
use ralph_core::worker::{blocked_notice, Attention, BlockedContent, Report, ReportKind, Sender};
use ralph_server::backoff::wait_unless;
use ralph_server::chat::ask::Ask;
use ralph_server::chat::port::{SessionPort, TurnCall};
use ralph_server::chat::serve_proto::{
    decode_frame, encode_frame, AskKind, AskReply, ClientMsg, ServerMsg, ThreadCmd, WireReport,
    WireScreen, VERSION,
};
use ralph_server::chat::turn::TurnOutcome;
use ralph_server::warn::{notice, warn_if_err};
use reedline::{DefaultPrompt, Reedline, Signal};
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::io::{self, BufRead, BufReader, IsTerminal, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

const POLL: Duration = Duration::from_millis(100);
const DIAL_FIRST_DELAY: Duration = Duration::from_millis(250);
const DIAL_DELAY_CAP: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq)]
enum Step {
    Render(TurnEvent),
    Finished,
    Screen(WireScreen),
    Prefill(String),
    Failed(String),
    Push(Push),
    ChatAsk(BlockedContent),
    Question(String),
    Edit(PathBuf),
    Ignored,
}

#[derive(Debug, PartialEq)]
struct Push {
    line: String,
    needs_user: Option<Report>,
}

fn on_frame(msg: ServerMsg) -> Step {
    match msg {
        ServerMsg::Turn { event } => Step::Render(event),
        ServerMsg::TurnDone => Step::Finished,
        ServerMsg::Error { message } => Step::Failed(message),
        ServerMsg::Ask {
            ask: AskKind::Line { prompt },
        } => Step::Question(prompt),
        ServerMsg::Ask {
            ask: AskKind::Edit { path },
        } => Step::Edit(path),
        ServerMsg::Screen(screen) => Step::Screen(screen),
        ServerMsg::Prefill { line } => Step::Prefill(line),
        ServerMsg::Blocked {
            worker,
            content: Some(content),
            ..
        } if worker == CHAT_TARGET => Step::ChatAsk(content),
        _ => read_push(&msg).map_or(Step::Ignored, Step::Push),
    }
}

fn remote_blocks(blocks: Vec<OutputBlock>, stdout_is_tty: bool) -> Vec<OutputBlock> {
    blocks
        .into_iter()
        .filter(|block| {
            stdout_is_tty
                || !matches!(
                    block,
                    OutputBlock::ToolInvocation(_) | OutputBlock::ToolResult(_)
                )
        })
        .collect()
}

fn remote_event(event: TurnEvent, stdout_is_tty: bool) -> TurnEvent {
    match event {
        TurnEvent::Blocks(blocks) => TurnEvent::Blocks(remote_blocks(blocks, stdout_is_tty)),
        other => other,
    }
}

fn needing_user(wire: &WireReport) -> Option<Report> {
    let status = ReportKind::parse(&wire.status)?;
    match status.attention() {
        Attention::NeedsUser => Some(Report {
            from: Sender::parse(&wire.worker).ok()?,
            at: DateTime::parse_from_rfc3339(&wire.at).ok()?.to_utc(),
            status,
            text: wire.text.clone(),
        }),
        Attention::Informs => None,
    }
}

fn read_push(msg: &ServerMsg) -> Option<Push> {
    match msg {
        ServerMsg::Blocked {
            thread,
            label,
            worker,
            content,
        } => Some(Push {
            line: blocked_notice(
                label
                    .as_ref()
                    .map(ThreadLabel::as_str)
                    .or(thread.as_ref().map(ThreadId::as_str)),
                worker,
                content.as_ref(),
            ),
            needs_user: None,
        }),
        ServerMsg::Notice { text } => Some(Push {
            line: strip_controls(text).to_string(),
            needs_user: None,
        }),
        ServerMsg::Alert { thread, notice } => Some(Push {
            line: strip_controls(&match thread {
                Some(thread) => format!("{thread}: {notice}"),
                None => notice.clone(),
            })
            .to_string(),
            needs_user: None,
        }),
        ServerMsg::Inbox {
            thread,
            report,
            unread,
        } => {
            let label = thread.as_ref().map_or("main", ThreadId::as_str);
            let line = format!(
                "{label}/{} {} ({unread} unread): {}",
                report.worker, report.status, report.text
            );
            let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
            Some(Push {
                line: truncate_string(&strip_controls(&line), 240),
                needs_user: needing_user(report),
            })
        }
        _ => None,
    }
}

#[derive(Debug)]
struct Refused(String);

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for Refused {}

fn keeps_chat_open(err: &(dyn Error + 'static)) -> bool {
    err.is::<Refused>()
}

fn state_label(state: State) -> &'static str {
    match state {
        State::Idle => "idle",
        State::Working => "working",
        State::Done => "done",
        State::Blocked(_) => "blocked",
        State::Clear => "clear",
    }
}

fn status_summary(
    attached: Option<&str>,
    state: State,
    unread: usize,
    blocked: &[String],
    stage: usize,
) -> String {
    let mut line = format!(
        "{}: {}, {unread} unread",
        attached.unwrap_or("main"),
        state_label(state)
    );
    if !blocked.is_empty() {
        line.push_str(&format!(", blocked: {}", blocked.join(", ")));
    }
    if stage > 0 {
        line.push_str(&format!(", stage {stage}"));
    }
    line
}

fn send_it_request(route: &Route, thread: Option<ThreadRef>, width: usize) -> Option<ClientMsg> {
    match route {
        Route::SendIt(command) => Some(ClientMsg::SendIt {
            thread,
            command: command.clone(),
            width,
        }),
        _ => None,
    }
}

fn thread_request(route: &Route) -> Option<Result<ThreadCmd, String>> {
    let cmd = |cmd| Some(Ok(cmd));
    match route {
        Route::Switch { parsed, .. } => match parsed {
            Ok(SwitchRequest::Main) => cmd(ThreadCmd::Main),
            Ok(SwitchRequest::Thread(name)) => cmd(ThreadCmd::Switch { name: name.clone() }),
            Err(usage) => Some(Err(usage.clone())),
        },
        Route::ThreadOp { op, .. } => match op {
            Ok(ThreadOp::Ls) => Some(Err("/thread ls is not served over --connect".into())),
            Ok(ThreadOp::Open(opts)) => cmd(ThreadCmd::Open {
                name: opts.name.clone(),
                new: opts.new,
                model: opts.model.clone(),
                auto: opts.auto,
            }),
            Ok(ThreadOp::Pull(name)) => cmd(ThreadCmd::Pull { name: name.clone() }),
            Ok(ThreadOp::Park(name)) => cmd(ThreadCmd::Park { name: name.clone() }),
            Ok(ThreadOp::Revive(name)) => cmd(ThreadCmd::Revive { name: name.clone() }),
            Ok(ThreadOp::Drop(name)) => cmd(ThreadCmd::Drop { name: name.clone() }),
            Ok(ThreadOp::Merge { name, view }) => cmd(ThreadCmd::Merge {
                name: name.clone(),
                view: *view,
            }),
            Err(usage) => Some(Err(usage.clone())),
        },
        _ => None,
    }
}

fn attached_after(current: Option<ThreadRef>, cmd: &ThreadCmd) -> Option<ThreadRef> {
    match cmd {
        ThreadCmd::Switch { name } => Some(name.clone()),
        ThreadCmd::Main => None,
        _ => current,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WaitStep {
    Continue,
    SendCancel,
    Exit,
}

fn wait_step(terminated: bool, cancelled: bool, sent: bool) -> WaitStep {
    if terminated {
        WaitStep::Exit
    } else if cancelled && !sent {
        WaitStep::SendCancel
    } else {
        WaitStep::Continue
    }
}

fn question_reply(answer: Option<String>, terminated: bool) -> Option<AskReply> {
    (!terminated).then_some(AskReply::Line(answer))
}

fn cancel_sent_after_question(sent: bool, tripped_before: bool, cancelled: bool) -> bool {
    sent || (cancelled && !tripped_before)
}

#[derive(Debug, PartialEq, Eq)]
enum PromptStep {
    Send(String),
    Continue,
    Exit(Departure),
}

fn prompt_step(signal: Signal, terminated: bool) -> PromptStep {
    if terminated {
        return PromptStep::Exit(Departure::Restart);
    }
    match signal {
        Signal::Success(line) => PromptStep::Send(line),
        Signal::CtrlD => PromptStep::Exit(Departure::UserQuit),
        _ => PromptStep::Continue,
    }
}

fn read_prompt_until<T>(
    mut read: impl FnMut() -> io::Result<T>,
    terminated: impl Fn() -> bool,
) -> io::Result<Option<T>> {
    loop {
        if terminated() {
            return Ok(None);
        }
        match read() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            outcome => return outcome.map(Some),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum DialStep {
    Retry(Duration),
    Fail,
}

fn dial_step(kind: io::ErrorKind, failures: u32) -> DialStep {
    use io::ErrorKind::{
        BrokenPipe, ConnectionRefused, ConnectionReset, NotConnected, NotFound, UnexpectedEof,
    };
    match kind {
        NotFound | ConnectionRefused | UnexpectedEof | ConnectionReset | BrokenPipe
        | NotConnected => DialStep::Retry(
            DIAL_FIRST_DELAY
                .saturating_mul(2u32.saturating_pow(failures))
                .min(DIAL_DELAY_CAP),
        ),
        _ => DialStep::Fail,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Loss {
    Unsent,
    Unanswered,
}

impl fmt::Display for Loss {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ralph serve closed the connection")
    }
}

impl Error for Loss {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reattach {
    Restored,
    FellBackToMain,
}

#[derive(Debug, PartialEq, Eq)]
enum AfterReconnect {
    Resend,
    NotResent,
}

fn after_reconnect(loss: Loss, reattach: Reattach) -> AfterReconnect {
    match (loss, reattach) {
        (Loss::Unsent, Reattach::Restored) => AfterReconnect::Resend,
        _ => AfterReconnect::NotResent,
    }
}

fn try_read(
    reader: &mut BufReader<UnixStream>,
    line: &mut String,
) -> Result<Option<ServerMsg>, Box<dyn Error>> {
    match reader.read_line(line) {
        Ok(0) => Err(Loss::Unanswered.into()),
        Ok(_) if line.ends_with('\n') => {
            let frame = decode_frame::<ServerMsg>(line.trim_end())?;
            line.clear();
            Ok(Some(frame.body))
        }
        Ok(_) => Ok(None),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(None)
        }
        Err(e) if e.kind() == io::ErrorKind::ConnectionReset => Err(Loss::Unanswered.into()),
        Err(e) => Err(e.into()),
    }
}

fn greet(
    socket: &Path,
    stop: impl Fn() -> bool,
) -> Result<Option<BufReader<UnixStream>>, Box<dyn Error>> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(POLL))?;
    stream.write_all(encode_frame(1, &ClientMsg::Hello { proto: VERSION }).as_bytes())?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    while !stop() {
        match try_read(&mut reader, &mut line)? {
            Some(ServerMsg::Hello { .. }) => return Ok(Some(reader)),
            Some(ServerMsg::Error { message }) => return Err(message.into()),
            Some(_) => return Err("ralph serve did not answer the hello".into()),
            None => {}
        }
    }
    Ok(None)
}

enum Dialed<T> {
    Up(T),
    UserQuit,
    Terminated,
}

fn error_kind(error: &(dyn Error + 'static)) -> Option<io::ErrorKind> {
    if error.is::<Loss>() {
        return Some(io::ErrorKind::UnexpectedEof);
    }
    error.downcast_ref::<io::Error>().map(io::Error::kind)
}

fn dial<T>(
    socket: &Path,
    mut attempt: impl FnMut(&dyn Fn() -> bool) -> Result<Option<T>, Box<dyn Error>>,
) -> Result<Dialed<T>, Box<dyn Error>> {
    let cancel = CancelToken::default();
    let _armed = signal::arm(&cancel);
    let stop = || cancel.is_cancelled() || signal::is_terminated();
    let mut failures = 0;
    while !stop() {
        let error = match attempt(&stop) {
            Ok(Some(up)) => return Ok(Dialed::Up(up)),
            Ok(None) => continue,
            Err(error) => error,
        };
        let step = error_kind(&*error).map_or(DialStep::Fail, |kind| dial_step(kind, failures));
        let DialStep::Retry(delay) = step else {
            return Err(error);
        };
        if failures == 0 {
            notice(format!(
                "waiting for ralph serve at {}. Ctrl-C quits.",
                socket.display()
            ));
        }
        failures = failures.saturating_add(1);
        wait_unless(stop, delay);
    }
    Ok(if signal::is_terminated() {
        Dialed::Terminated
    } else {
        Dialed::UserQuit
    })
}

struct RemoteSession {
    socket: PathBuf,
    stream: RefCell<BufReader<UnixStream>>,
    next_id: Cell<u64>,
    turns: Cell<u64>,
    attached: RefCell<Option<ThreadRef>>,
    sink: Box<dyn TurnSink>,
    stdout_is_tty: bool,
    alert: AlertConfig,
    editor: Vec<String>,
    prefill: RefCell<Option<String>>,
}

impl RemoteSession {
    fn greeted(
        socket: &Path,
        reader: BufReader<UnixStream>,
        sink: Box<dyn TurnSink>,
        alert: AlertConfig,
        editor: Vec<String>,
    ) -> Self {
        Self {
            socket: socket.to_path_buf(),
            stream: RefCell::new(reader),
            next_id: Cell::new(2),
            turns: Cell::new(0),
            attached: RefCell::new(None),
            sink,
            stdout_is_tty: io::stdout().is_terminal(),
            alert,
            prefill: RefCell::new(None),
            editor,
        }
    }

    fn ask(&self, msg: &ClientMsg) -> Result<Option<ServerMsg>, Box<dyn Error>> {
        self.ask_until(msg, signal::is_terminated)
    }

    fn ask_until(
        &self,
        msg: &ClientMsg,
        stop: impl Fn() -> bool,
    ) -> Result<Option<ServerMsg>, Box<dyn Error>> {
        self.write(msg)?;
        self.read_reply(stop)
    }

    fn read_reply(&self, stop: impl Fn() -> bool) -> Result<Option<ServerMsg>, Box<dyn Error>> {
        loop {
            let Some(msg) = self.read_frame_with(&mut String::new(), None, &stop)? else {
                return Ok(None);
            };
            if let Some(push) = read_push(&msg) {
                self.show(push);
            } else {
                return Ok(Some(msg));
            }
        }
    }

    fn reattach(&self, stop: impl Fn() -> bool) -> Result<Option<Reattach>, Box<dyn Error>> {
        let Some(name) = self.attached.borrow().clone() else {
            return Ok(Some(Reattach::Restored));
        };
        let switch = ClientMsg::Thread(ThreadCmd::Switch { name: name.clone() });
        if self.ask_until(&switch, &stop)?.is_none() {
            return Ok(None);
        }
        let status = ClientMsg::Status {
            thread: Some(name.clone()),
        };
        match self.ask_until(&status, &stop)? {
            None => return Ok(None),
            Some(ServerMsg::Status { turns, .. }) => {
                self.turns.set(turns);
                return Ok(Some(Reattach::Restored));
            }
            Some(ServerMsg::Error { .. }) => {}
            Some(_) => return Err("ralph serve did not answer the status request".into()),
        }
        let main = ClientMsg::Thread(ThreadCmd::Main);
        if self.ask_until(&main, &stop)?.is_none() {
            return Ok(None);
        }
        self.attached.take();
        println!("thread {name} is not open, now on main. /thread open {name} opens it");
        Ok(Some(Reattach::FellBackToMain))
    }

    fn show(&self, push: Push) {
        notice(push.line);
        let Some(report) = push.needs_user.filter(|_| self.alert.enabled()) else {
            return;
        };
        let focus = inbox_alert::focus();
        if let Some(alert) = inbox_alert(
            &[&report],
            focus,
            State::Idle,
            &self.alert,
            &ThreadLabel::of,
        ) {
            inbox_alert::deliver(&alert);
        }
    }

    fn status_line(&self) -> Result<Option<String>, Box<dyn Error>> {
        let attached = self.attached.borrow().clone();
        let Some(reply) = self.ask(&ClientMsg::Status {
            thread: attached.clone(),
        })?
        else {
            return Ok(None);
        };
        match reply {
            ServerMsg::Status {
                report,
                unread,
                blocked,
                turns,
                stage,
            } => {
                self.turns.set(turns);
                let label = attached.as_ref().map(ToString::to_string);
                Ok(Some(status_summary(
                    label.as_deref(),
                    report.state,
                    unread,
                    &blocked,
                    stage,
                )))
            }
            ServerMsg::Error { message } => Err(Refused(message).into()),
            _ => Err("ralph serve did not answer the status request".into()),
        }
    }

    fn thread(&self, cmd: ThreadCmd) -> Result<Option<String>, Box<dyn Error>> {
        let Some(reply) = self.ask(&ClientMsg::Thread(cmd.clone()))? else {
            return Ok(None);
        };
        match reply {
            ServerMsg::Done { message } => {
                let current = self.attached.take();
                *self.attached.borrow_mut() = attached_after(current, &cmd);
                Ok(Some(message))
            }
            ServerMsg::Error { message } => Err(Refused(message).into()),
            _ => Err("ralph serve did not answer the thread request".into()),
        }
    }

    fn send_it_screen(&self, request: ClientMsg) -> Result<Option<String>, Box<dyn Error>> {
        let cancel = CancelToken::default();
        let _armed = signal::arm(&cancel);
        match self.exchange(&request, &cancel)? {
            None => Ok(None),
            Some(Some(screen)) => Ok(Some(screen.for_terminal(self.stdout_is_tty).to_string())),
            Some(None) => Err("ralph serve did not answer the send-it request".into()),
        }
    }

    fn exchange(
        &self,
        request: &ClientMsg,
        cancel: &CancelToken,
    ) -> Result<Option<Option<WireScreen>>, Box<dyn Error>> {
        self.write(request)?;
        let mut line = String::new();
        let mut sent = false;
        loop {
            let Some(msg) = self.read_frame(&mut line, Some((cancel, &mut sent)))? else {
                return Ok(None);
            };
            match on_frame(msg) {
                Step::Render(event) => self.sink.emit(remote_event(event, self.stdout_is_tty)),
                Step::Finished => {
                    self.turns.set(self.turns.get() + 1);
                    return Ok(Some(None));
                }
                Step::Screen(screen) => return Ok(Some(Some(screen))),
                Step::Prefill(line) => *self.prefill.borrow_mut() = Some(line),
                Step::Failed(message) => return Err(Refused(message).into()),
                Step::Push(push) => self.show(push),
                Step::ChatAsk(content) => {
                    let tripped_before = cancel.is_cancelled();
                    self.answer_chat_ask(&content);
                    sent = cancel_sent_after_question(sent, tripped_before, cancel.is_cancelled());
                }
                Step::Question(prompt) => {
                    let tripped_before = cancel.is_cancelled();
                    let answer = Keyboard { editor: &[] }.answer(&prompt);
                    if let Some(answer) = question_reply(answer, signal::is_terminated()) {
                        self.write(&ClientMsg::Reply { answer })?;
                    }
                    sent = cancel_sent_after_question(sent, tripped_before, cancel.is_cancelled());
                }
                Step::Edit(path) => {
                    let tripped_before = cancel.is_cancelled();
                    let edited = open_in_editor(&self.editor, &path).map_err(|e| e.to_string());
                    if !signal::is_terminated() {
                        self.write(&ClientMsg::Reply {
                            answer: AskReply::Edited(edited),
                        })?;
                    }
                    sent = cancel_sent_after_question(sent, tripped_before, cancel.is_cancelled());
                }
                Step::Ignored => {}
            }
        }
    }

    fn answer(&self, args: AnswerArgs) -> Result<Option<String>, Box<dyn Error>> {
        let thread = self.attached.borrow().clone();
        let Some(reply) = self.ask(&ClientMsg::Answer {
            thread,
            worker: args.worker,
            request: args.request,
            option: args.option,
        })?
        else {
            return Ok(None);
        };
        match reply {
            ServerMsg::Done { message } => Ok(Some(message)),
            ServerMsg::Error { message } => Err(Refused(message).into()),
            _ => Err("ralph serve did not answer the answer request".into()),
        }
    }

    fn write(&self, msg: &ClientMsg) -> Result<(), Box<dyn Error>> {
        let id = self.next_id.replace(self.next_id.get() + 1);
        self.stream
            .borrow_mut()
            .get_mut()
            .write_all(encode_frame(id, msg).as_bytes())
            .map_err(|e| match e.kind() {
                io::ErrorKind::BrokenPipe | io::ErrorKind::NotConnected => Loss::Unsent.into(),
                _ => e.into(),
            })
    }

    fn read_frame(
        &self,
        line: &mut String,
        cancel: Option<(&CancelToken, &mut bool)>,
    ) -> Result<Option<ServerMsg>, Box<dyn Error>> {
        self.read_frame_with(line, cancel, signal::is_terminated)
    }

    fn read_frame_with(
        &self,
        line: &mut String,
        cancel: Option<(&CancelToken, &mut bool)>,
        terminated: impl Fn() -> bool,
    ) -> Result<Option<ServerMsg>, Box<dyn Error>> {
        let mut cancel = cancel;
        loop {
            if terminated() {
                return Ok(None);
            }
            if let Some(msg) = try_read(&mut self.stream.borrow_mut(), line)? {
                return Ok(Some(msg));
            }
            let (cancelled, sent) = match cancel.as_ref() {
                Some((token, sent)) => (token.is_cancelled(), **sent),
                None => (false, false),
            };
            match wait_step(terminated(), cancelled, sent) {
                WaitStep::Exit => return Ok(None),
                WaitStep::SendCancel => {
                    if let Some((_, sent)) = cancel.as_mut() {
                        **sent = true;
                    }
                    warn_if_err(self.cancel_remote(), "Failed to cancel the turn");
                }
                WaitStep::Continue => {}
            }
        }
    }

    fn cancel_remote(&self) -> io::Result<()> {
        self.side(&ClientMsg::Cancel {
            thread: self.attached.borrow().clone(),
        })
        .map(|_| ())
    }
}

impl SessionPort for RemoteSession {
    fn around(&self, run: &mut dyn FnMut()) {
        run();
    }

    fn turn(&self, call: &TurnCall, cancel: &CancelToken) -> Result<TurnOutcome, Box<dyn Error>> {
        let request = ClientMsg::Send {
            thread: None,
            text: call.sent.to_owned(),
        };
        Ok(match self.exchange(&request, cancel)? {
            None => TurnOutcome::Exit,
            Some(_) => TurnOutcome::Replied,
        })
    }

    fn set_phase(&self, _phase: Phase) {}

    fn refresh(&self) {
        warn_if_err(self.status_line(), "Failed to read the serve status");
    }

    fn status(&self) -> Status {
        Status::default()
    }

    fn unread(&self) -> Vec<Report> {
        Vec::new()
    }

    fn take_cost(&self) -> Option<f64> {
        None
    }

    fn turns(&self) -> u64 {
        self.turns.get()
    }

    fn end_session(&self) {
        let closed = self.stream.borrow().get_ref().shutdown(Shutdown::Both);
        warn_if_err(
            closed.or_else(|e| match e.kind() {
                io::ErrorKind::NotConnected => Ok(()),
                _ => Err(e),
            }),
            "Failed to close the connection",
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    Continue,
    Exit,
}

fn send(remote: &RemoteSession, text: &str) -> Result<Flow, Box<dyn Error>> {
    let call = TurnCall {
        trigger: Trigger::User,
        logged: &[],
        sent: text,
    };
    let (outcome, _) = run_turn(remote, &call, |run| {
        let cancel = CancelToken::default();
        let _armed = signal::arm(&cancel);
        run(&cancel);
        Queue::default()
    })?;
    Ok(if outcome == TurnOutcome::Exit {
        Flow::Exit
    } else {
        Flow::Continue
    })
}

fn settle(result: Result<Flow, Box<dyn Error>>) -> Result<Flow, Box<dyn Error>> {
    match result {
        Err(err) if keeps_chat_open(&*err) => {
            println!("{err}");
            Ok(Flow::Continue)
        }
        other => other,
    }
}

fn print_or_exit(reply: Option<String>) -> Flow {
    match reply {
        Some(text) => {
            println!("{text}");
            Flow::Continue
        }
        None => Flow::Exit,
    }
}

fn handle(remote: &RemoteSession, line: &str) -> Result<Flow, Box<dyn Error>> {
    let route = route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new());
    if let Route::Send(text) = &route {
        return send(remote, text);
    }
    if let Route::Answer(parsed) = route {
        return match parsed {
            Ok(args) => Ok(print_or_exit(remote.answer(args)?)),
            Err(usage) => {
                println!("{usage}");
                Ok(Flow::Continue)
            }
        };
    }
    if let Some(request) =
        send_it_request(&route, remote.attached.borrow().clone(), screen_columns())
    {
        return Ok(print_or_exit(remote.send_it_screen(request)?));
    }
    if let Route::Stage(command) = &route {
        return Ok(print_or_exit(stage::run(remote, command, line)?));
    }
    if let Route::CloseThread { parsed, .. } = route {
        return Ok(print_or_exit(remote.close(parsed)?));
    }
    match thread_request(&route) {
        Some(Ok(cmd)) => Ok(print_or_exit(remote.thread(cmd)?)),
        Some(Err(message)) => {
            println!("{message}");
            Ok(Flow::Continue)
        }
        None if matches!(route, Route::Ignore) || line.trim().is_empty() => Ok(Flow::Continue),
        None => {
            println!("{} is not served over --connect", line.trim());
            Ok(Flow::Continue)
        }
    }
}

fn reconnect(remote: &RemoteSession) -> Result<Dialed<Reattach>, Box<dyn Error>> {
    dial(&remote.socket, |stop| {
        let Some(reader) = greet(&remote.socket, stop)? else {
            return Ok(None);
        };
        *remote.stream.borrow_mut() = reader;
        remote.reattach(stop)
    })
}

fn deliver(remote: &RemoteSession, line: &str) -> Result<Option<Departure>, Box<dyn Error>> {
    let mut resent = false;
    loop {
        let error = match settle(handle(remote, line)) {
            Ok(Flow::Continue) => return Ok(None),
            Ok(Flow::Exit) => return Ok(Some(Departure::Restart)),
            Err(error) => error,
        };
        let Some(&seen) = error.downcast_ref::<Loss>() else {
            return Err(error);
        };
        let reattach = match reconnect(remote)? {
            Dialed::Up(reattach) => reattach,
            Dialed::UserQuit => return Ok(Some(Departure::UserQuit)),
            Dialed::Terminated => return Ok(Some(Departure::Restart)),
        };
        let loss = if resent { Loss::Unanswered } else { seen };
        if after_reconnect(loss, reattach) == AfterReconnect::NotResent {
            println!(
                "{}",
                match loss {
                    Loss::Unsent => "reconnected, thread not open, not sent",
                    Loss::Unanswered => "reply lost, not sent again",
                }
            );
            return Ok(None);
        }
        println!("reconnected");
        resent = true;
    }
}

pub(super) fn run(
    socket: &Path,
    alert: AlertConfig,
    editor: Vec<String>,
) -> Result<Departure, Box<dyn Error>> {
    warn_if_err(signal::init(), "Failed to initialize signal handler");
    let theme = ThemeConfig::from_config_and_env();
    let sink = TerminalSink::new(None, &theme, screen_columns)?;
    let reader = match dial(socket, |stop| greet(socket, stop))? {
        Dialed::Up(reader) => reader,
        Dialed::UserQuit => return Ok(Departure::UserQuit),
        Dialed::Terminated => return Ok(Departure::Restart),
    };
    let remote = RemoteSession::greeted(socket, reader, Box::new(sink), alert, editor);
    if settle(remote.status_line().map(print_or_exit))? == Flow::Exit {
        remote.end_session();
        return Ok(Departure::Restart);
    }
    let break_flag = Arc::new(AtomicBool::new(false));
    let _term_break = signal::arm_terminate(&break_flag);
    let mut editor = Reedline::create().with_break_signal(Arc::clone(&break_flag));
    let prompt = DefaultPrompt::default();
    let mut departure = Departure::Restart;
    while let Some(sig) = read_prompt_until(
        || {
            fill_prompt(&mut editor, remote.prefill.take().as_deref());
            editor.read_line(&prompt)
        },
        signal::is_terminated,
    )? {
        match prompt_step(sig, signal::is_terminated()) {
            PromptStep::Send(line) => {
                if let Some(how) = deliver(&remote, &line)? {
                    departure = how;
                    break;
                }
            }
            PromptStep::Continue => {}
            PromptStep::Exit(how) => {
                departure = how;
                break;
            }
        }
    }
    remote.end_session();
    Ok(departure)
}

mod close;
mod idle;
mod permission;
mod stage;
#[cfg(test)]
mod tests;
