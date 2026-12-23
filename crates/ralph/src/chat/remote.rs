use crate::chat::cell::ShellState;
use crate::chat::editor::edit_temp_file;
use crate::chat::mute::Alerts;
use crate::chat::pane::{open, Inbound, Setup, StatusLine, Steered};
use crate::chat::schedule::Keyboard;
use crate::chat::stash::DraftStash;
use crate::chat::terminal::PartialMode;
use crate::inbox_alert;
use crate::signal;
use crate::theme_slots::ResolveColors;
use crate::warn::print_above_prompt;
use deliver::deliver;
pub(super) use editor::pasted_text;
use editor::PromptEditor;
pub(super) use editor::PromptSetup;
use frame::{on_frame, read_caught_up, read_push, remote_event, Origin, Push, Step};
use handle::handle;
use idle::{lock, next_frame, HoldInput, Seen, Wire};
use printer::{Printer, Stdout};
use ralph_core::cancel::CancelToken;
use ralph_core::chat_answer::AnswerArgs;
use ralph_core::chat_edit_mode::resolve_edit_mode;
use ralph_core::chat_pair::PairId;
use ralph_core::chat_status::{Route, Status};
use ralph_core::chat_surf::Place;
use ralph_core::chat_switch::SwitchRequest;
use ralph_core::chat_thread::ThreadRef;
use ralph_core::chat_thread_cmd::ThreadOp;
use ralph_core::inbox_alert::AlertConfig;
use ralph_core::program_resume::Departure;
use ralph_core::program_status::{Phase, State};
use ralph_core::serve_access::ConnectTarget;
use ralph_core::serve_close::Consent;
use ralph_core::serve_remote::{version_mismatch_client, FrameError};
use ralph_core::serve_supervisor::SHUTTING_DOWN;
use ralph_core::status_segments::Separator;
use ralph_core::turn_event::{TurnEvent, TurnSink};
use ralph_core::worker::Report;
use ralph_server::backoff::wait_unless;
use ralph_server::chat::port::{SessionPort, TurnCall};
use ralph_server::chat::serve_proto::{
    encode_frame, AskReply, ClientMsg, EditOutcome, ServerMsg, ThreadCmd, TurnCursor, WireScreen,
    VERSION,
};
use ralph_server::chat::serve_stream::ServeStream;
use ralph_server::chat::turn::TurnOutcome;
use ralph_server::config::AppConfig;
use ralph_server::subprocess::OutputGate;
use ralph_server::warn::{notice, warn_if_err};
use reedline::Signal;
use std::cell::{Cell, RefCell};
use std::error::Error;
use std::fmt;
use std::io::{self, IsTerminal, Write};
use std::net::Shutdown;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PANE_ROWS: usize = 1024;
const POLL: Duration = Duration::from_millis(100);
const DIAL_FIRST_DELAY: Duration = Duration::from_millis(250);
const DIAL_DELAY_CAP: Duration = Duration::from_secs(5);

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

fn thread_request(route: &Route, consent: Consent) -> Option<Result<ThreadCmd, String>> {
    let cmd = |cmd| Some(Ok(cmd));
    match route {
        Route::Switch { parsed, .. } => match parsed {
            Ok(SwitchRequest::Main) => cmd(ThreadCmd::Main),
            Ok(SwitchRequest::Thread(name)) => cmd(ThreadCmd::Switch { name: name.clone() }),
            Ok(SwitchRequest::Create(opts)) => cmd(ThreadCmd::SwitchCreate {
                name: opts.name.clone(),
                model: opts.model.clone(),
                auto: opts.auto,
            }),
            Err(usage) => Some(Err(usage.clone())),
        },
        Route::ThreadOp { op, .. } => match op {
            Ok(ThreadOp::Ls { .. }) => None,
            Ok(ThreadOp::Open(opts)) => cmd(ThreadCmd::Open {
                name: opts.name.clone(),
                new: opts.new,
                model: opts.model.clone(),
                auto: opts.auto,
            }),
            Ok(ThreadOp::Pull(name)) => cmd(ThreadCmd::Pull { name: name.clone() }),
            Ok(ThreadOp::Park(name)) => cmd(ThreadCmd::Park { name: name.clone() }),
            Ok(ThreadOp::Revive(name)) => cmd(ThreadCmd::Revive { name: name.clone() }),
            Ok(ThreadOp::Drop(name)) => cmd(ThreadCmd::Drop {
                name: name.clone(),
                consent,
            }),
            Ok(ThreadOp::Merge { name, view }) => cmd(ThreadCmd::Merge {
                name: name.clone(),
                view: *view,
                consent,
            }),
            Err(usage) => Some(Err(usage.clone())),
        },
        _ => None,
    }
}

fn attached_after(current: Option<ThreadRef>, cmd: &ThreadCmd) -> Option<ThreadRef> {
    match cmd {
        ThreadCmd::Switch { name } | ThreadCmd::SwitchCreate { name, .. } => Some(name.clone()),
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
            Err(_) if terminated() => return Ok(None),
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
        BrokenPipe, ConnectionRefused, ConnectionReset, HostUnreachable, NetworkUnreachable,
        NotConnected, NotFound, TimedOut, UnexpectedEof,
    };
    match kind {
        NotFound | ConnectionRefused | UnexpectedEof | ConnectionReset | BrokenPipe
        | NotConnected | TimedOut | HostUnreachable | NetworkUnreachable => {
            DialStep::Retry(redial::dial_delay(failures))
        }
        _ => DialStep::Fail,
    }
}

const NOT_SENT: &str = "reconnected, thread not open, not sent";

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AfterReconnect {
    Resend,
    NotResent,
}

fn across_attempts(fell_back: &mut bool, reattach: Reattach) -> Reattach {
    *fell_back |= reattach == Reattach::FellBackToMain;
    match fell_back {
        true => Reattach::FellBackToMain,
        false => reattach,
    }
}

fn after_reconnect(loss: Loss, reattach: Reattach) -> AfterReconnect {
    match (loss, reattach) {
        (Loss::Unsent, Reattach::Restored) => AfterReconnect::Resend,
        _ => AfterReconnect::NotResent,
    }
}

fn greet(target: &ConnectTarget, stop: impl Fn() -> bool) -> Result<Option<Wire>, Box<dyn Error>> {
    let mut stream = ServeStream::dial(target)?;
    stream.set_read_timeout(Some(POLL))?;
    stream.write_all(encode_frame(1, &ClientMsg::Hello { proto: VERSION }).as_bytes())?;
    let mut wire = Wire::new(stream);
    while !stop() {
        let frame = match next_frame(&mut wire.reader, &mut wire.partial) {
            Ok(frame) => frame,
            Err(error) => {
                if let Some(FrameError::VersionMismatch { got, expected }) =
                    error.downcast_ref::<FrameError>()
                {
                    return Err(version_mismatch_client(*got, *expected).into());
                }
                return Err(error);
            }
        };
        match frame {
            Some(ServerMsg::Hello {
                meta,
                serve_id,
                head_seq,
                ..
            }) => {
                wire.meta = meta;
                wire.serve_id = Some(serve_id);
                wire.last_seq = head_seq;
                wire.touch();
                return Ok(Some(wire));
            }
            Some(ServerMsg::Error { message }) if message == SHUTTING_DOWN => {
                return Err(io::Error::new(io::ErrorKind::ConnectionRefused, message).into());
            }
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
    target: &ConnectTarget,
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
                "waiting for ralph serve at {target}. Ctrl-C quits."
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
    target: ConnectTarget,
    stream: Arc<Mutex<Wire>>,
    next_id: Cell<u64>,
    lost: Cell<Option<deliver::Lost>>,
    turns: Cell<u64>,
    attached: RefCell<Option<ThreadRef>>,
    earlier: RefCell<Option<Place>>,
    web: RefCell<crate::web::chat::Web>,
    sink: Box<dyn TurnSink>,
    stdout_is_tty: bool,
    alert: Alerts,
    editor: Vec<String>,
    prefill: RefCell<Option<String>>,
    stash: DraftStash,
    auto_hold: RefCell<Option<String>>,
    unanswered: Cell<bool>,
    config: AppConfig,
    shell: RefCell<ShellState>,
    prepared: RefCell<Option<String>>,
    typing: typing::Typing,
    shown: display::Shown,
    printer: Arc<dyn Printer>,
    pair: Option<PairId>,
    pane: u64,
}

fn show(alerts: &Alerts, push: Push) {
    ring(alerts, &push);
    print_push(alerts, push);
}

fn print_push(alerts: &Alerts, push: Push) {
    if push.origin != Origin::Inbox || alerts.prints_inbox() {
        notice(push.line);
    }
}

fn ring(alerts: &Alerts, push: &Push) {
    let need = push.needs_user.as_ref();
    if let Some(alert) = need.and_then(|need| need.alert(&alerts.current())) {
        inbox_alert::deliver(&alert);
    }
}

impl RemoteSession {
    fn greeted(
        target: &ConnectTarget,
        wire: Wire,
        sink: Box<dyn TurnSink>,
        alert: AlertConfig,
        editor: Vec<String>,
    ) -> Self {
        Self {
            target: target.clone(),
            stream: Arc::new(Mutex::new(wire)),
            next_id: Cell::new(watch::first_id()),
            lost: Cell::default(),
            turns: Cell::new(0),
            attached: RefCell::new(None),
            earlier: RefCell::new(None),
            web: RefCell::default(),
            sink,
            stdout_is_tty: io::stdout().is_terminal(),
            alert: Alerts::new(alert),
            prefill: RefCell::new(None),
            stash: DraftStash::default(),
            auto_hold: RefCell::default(),
            unanswered: Cell::default(),
            config: AppConfig::default(),
            shell: RefCell::default(),
            prepared: RefCell::default(),
            typing: typing::Typing::default(),
            shown: display::Shown::default(),
            printer: Arc::new(Stdout),
            pair: None,
            pane: watch::first_id(),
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

    pub(super) fn read_reply(
        &self,
        stop: impl Fn() -> bool,
    ) -> Result<Option<ServerMsg>, Box<dyn Error>> {
        loop {
            let Some(msg) = self.read_frame_with(None, &stop)? else {
                return Ok(None);
            };
            if let Some(push) = read_push(&msg) {
                show(&self.alert, push);
            } else {
                return Ok(Some(msg));
            }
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
                bar,
            } => {
                self.turns.set(turns);
                if let Some(bar) = bar {
                    self.alert.sync_remote(bar.mute);
                }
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
        let id = self.next_id.replace(self.next_id.get().wrapping_add(1));
        self.exchange_as((id, TurnCursor(0)), request, cancel)
    }

    fn exchange_as(
        &self,
        (id, from): (u64, TurnCursor),
        request: &ClientMsg,
        cancel: &CancelToken,
    ) -> Result<Option<Option<WireScreen>>, Box<dyn Error>> {
        self.auto_hold.take();
        self.unanswered.take();
        self.count_from(id, from);
        self.type_during(request, cancel);
        let ended = self.exchange_frames(id, request, cancel).inspect_err(|_| {
            self.auto_hold.take();
            self.sink.emit(TurnEvent::Idle);
        });
        let replied =
            matches!(ended, Ok(Some(_))) && !self.unanswered.get() && !cancel.is_cancelled();
        self.typing.stopped.set(!replied);
        self.typing.close(self.turn_end_wait(replied), || false);
        if let Steered::Tried(thread) = self.typing.steered.take() {
            self.hand_back(thread, ended.is_ok());
        }
        let lost = matches!(&ended, Err(error) if error.is::<Loss>());
        let seen = lock(&self.stream).seen;
        self.lost.set(lost.then(|| deliver::Lost {
            request: id,
            from: seen.frames,
            hold: seen.hold,
            resumes: Default::default(),
            cancel: cancel.clone(),
            gives_back: matches!(request, ClientMsg::Send { .. }),
        }));
        ended
    }

    pub(super) fn answer(&self, args: AnswerArgs) -> Result<Option<String>, Box<dyn Error>> {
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

    fn count_from(&self, request: u64, frames: TurnCursor) {
        lock(&self.stream).seen = Seen {
            request,
            frames,
            hold: None,
        };
    }

    fn write(&self, msg: &ClientMsg) -> Result<(), Box<dyn Error>> {
        let id = self.next_id.replace(self.next_id.get().wrapping_add(1));
        lock(&self.stream).send(&encode_frame(id, msg))
    }

    fn read_frame_with(
        &self,
        cancel: Option<(&CancelToken, &mut bool)>,
        terminated: impl Fn() -> bool,
    ) -> Result<Option<ServerMsg>, Box<dyn Error>> {
        self.read_frame_with_tick(cancel, terminated, || {})
    }

    fn cancel_remote(&self) -> io::Result<()> {
        let thread = self.attached.borrow().clone();
        Self::side(&self.target, &ClientMsg::Cancel { thread }).map(|_| ())
    }
}

impl SessionPort for RemoteSession {
    fn around(&self, run: &mut dyn FnMut()) {
        run();
    }

    fn turn(&self, call: &TurnCall, cancel: &CancelToken) -> Result<TurnOutcome, Box<dyn Error>> {
        let request = ClientMsg::Send {
            target: self.typing.target.borrow().clone(),
            text: call.sent.to_owned(),
        };
        Ok(match self.exchange(&request, cancel)? {
            None => TurnOutcome::Exit,
            Some(_) if self.unanswered.take() => TurnOutcome::Unanswered,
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
        let closed = lock(&self.stream).reader.get_ref().shutdown(Shutdown::Both);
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
    Quit,
}

impl Flow {
    fn departure(self) -> Option<Departure> {
        match self {
            Flow::Continue => None,
            Flow::Exit => Some(Departure::Restart),
            Flow::Quit => Some(Departure::UserQuit),
        }
    }
}

fn settle(
    remote: &RemoteSession,
    result: Result<Flow, Box<dyn Error>>,
) -> Result<Flow, Box<dyn Error>> {
    match result {
        Err(err) if keeps_chat_open(&*err) => {
            remote.printer.line(&err);
            Ok(Flow::Continue)
        }
        other => other,
    }
}

fn print_or_exit(remote: &RemoteSession, reply: Option<String>) -> Flow {
    match reply {
        Some(text) => {
            remote.printer.line(&text);
            Flow::Continue
        }
        None => Flow::Exit,
    }
}

fn arrive(remote: &RemoteSession, pane_mode: bool, recap: bool) -> Result<Flow, Box<dyn Error>> {
    let summary = remote.status_line().map(|line| match line {
        Some(_) if remote.pair.is_some() => Flow::Continue,
        line => print_or_exit(remote, line),
    });
    let flow = settle(remote, summary)?;
    if flow != Flow::Continue {
        return Ok(flow);
    }
    if recap {
        warn_if_err(editor::recap(remote), "Skipped the recap");
    }
    remote.report(&remote.first_catch_up(signal::is_terminated));
    if pane_mode {
        return Ok(Flow::Continue);
    }
    watch::watch(remote, None)
}

pub(super) fn run(
    target: &ConnectTarget,
    config: AppConfig,
    alert: AlertConfig,
    editor: Vec<String>,
    setup: PromptSetup,
) -> Result<Departure, Box<dyn Error>> {
    warn_if_err(signal::init(), "Failed to initialize signal handler");
    signal::ignore_sigttou();
    let keys = io::stdin().is_terminal().then(PartialMode::enter).flatten();
    let gate = Arc::new(OutputGate::new());
    let (sink, shown) = match setup.pair {
        Some(_) => display::open_prompt_pane(&config.chat),
        None => display::open(&gate, setup.thinking, &config.chat, target.clone())?,
    };
    let wire = match dial(target, |stop| greet(target, stop))? {
        Dialed::Up(wire) => wire,
        Dialed::UserQuit => return Ok(Departure::UserQuit),
        Dialed::Terminated => return Ok(Departure::Restart),
    };
    let mut remote = RemoteSession::greeted(target, wire, sink, alert, editor);
    lock(&remote.stream).liveness = config.serve.liveness();
    remote.config = config;
    remote.shown = shown;
    remote.pair = setup.pair.clone();
    if remote.pair.is_some() {
        remote.alert = remote.alert.clone().without_inbox_text();
    }
    if remote.claim_pair(signal::is_terminated)?.is_none() {
        return Ok(Departure::Restart);
    }
    let pane_mode = setup.pair.is_some() && io::stdin().is_terminal() && io::stdout().is_terminal();
    let (to, inbound) = std::sync::mpsc::channel();
    if pane_mode {
        remote.printer = Arc::new(panel::PanePrinter(to.clone()));
        remote.shell.borrow_mut().silence();
    }
    let desk = remote.desk(gate, setup.prefixes);
    remote.typing.desk = Some(desk.clone());
    if let Some(departure) = arrive(&remote, pane_mode, setup.recap && !pane_mode)?.departure() {
        remote.end_session();
        return Ok(departure);
    }
    let break_flag = Arc::new(AtomicBool::new(false));
    let _term_break = signal::arm_terminate(&break_flag);
    if pane_mode {
        drop(keys);
        let departure = run_in_pane(&mut remote, &setup, desk, (to, inbound));
        print_above_prompt(None);
        remote.leave_pane();
        let departure = departure?;
        remote.end_session();
        return Ok(departure);
    }
    let mut prompt = PromptEditor::new(&remote, &setup, &break_flag);
    drop(keys);
    let departure = converse_until_exit(&remote, &mut prompt);
    prompt.save_unsent();
    let departure = departure?;
    remote.end_session();
    Ok(departure)
}

fn run_in_pane(
    remote: &mut RemoteSession,
    setup: &PromptSetup,
    desk: typing::Desk,
    (to, inbound): (Sender<Inbound>, Receiver<Inbound>),
) -> Result<Departure, Box<dyn Error>> {
    let Some(pair) = setup.pair.clone() else {
        return Ok(Departure::Restart);
    };
    let (rows, rows_in) = std::sync::mpsc::sync_channel(PANE_ROWS);
    print_above_prompt(Some(rows));
    let shared = lock(&remote.stream).live.shared();
    let color = remote.stdout_is_tty;
    let status = StatusLine {
        colors: remote.config.theme.status.resolve().0,
        separator: match (color, remote.config.chat.status_powerline) {
            (false, _) => Separator::Bar,
            (true, true) => Separator::Powerline,
            (true, false) => Separator::Block,
        },
        alerts: remote.alert.clone(),
        leading: remote.config.theme.ui.resolve().0.ask_header,
    };
    let thread = remote.attached.borrow().clone();
    let (stream, target) = (Arc::clone(&remote.stream), remote.target.clone());
    let setup = Setup {
        side: Box::new(desk),
        status,
        pair,
        target: remote.target.to_string(),
        facts: Box::new(move || lock_shared(&shared)),
        rows: rows_in,
        editor: remote.editor.clone(),
        mode: resolve_edit_mode(remote.config.chat.edit_mode.as_deref()).0,
        links: crate::render::stdout_links(true),
        history: remote.pane_history(),
        thread,
        completer: Box::new(move |thread| {
            editor::remote_completer(Arc::clone(&stream), target.clone(), thread)
        }),
    };
    remote.typing.link = Some(open(setup, to, inbound)?);
    lock(&remote.stream).hold_input = HoldInput::PaneIdle;
    if let Some(departure) = watch::watch(remote, None)?.departure() {
        return Ok(departure);
    }
    remote.converse_in_pane()
}

fn lock_shared(
    shared: &Mutex<Option<ralph_server::chat::serve_proto::Bar>>,
) -> Option<ralph_server::chat::serve_proto::Bar> {
    shared.lock().ok().and_then(|bar| bar.clone())
}

fn converse_until_exit(
    remote: &RemoteSession,
    prompt: &mut PromptEditor,
) -> Result<Departure, Box<dyn Error>> {
    while let Some(sig) = read_prompt_until(|| prompt.read(), signal::is_terminated)? {
        match prompt_step(sig, signal::is_terminated()) {
            PromptStep::Send(line) => {
                if let Some(how) = hold::converse(remote, line)? {
                    return Ok(how);
                }
            }
            PromptStep::Continue => {}
            PromptStep::Exit(how) => return Ok(how),
        }
    }
    Ok(Departure::Restart)
}

mod bar;
mod catch_up;
mod cell;
mod close;
mod command;
mod deliver;
mod display;
mod early;
mod editor;
mod frame;
mod handle;
mod history;
mod hold;
mod idle;
mod inbox;
#[cfg(test)]
mod inbox_tests;
mod liveness;
mod local;
mod one_key;
pub(super) mod output;
mod pane;
mod panel;
pub(super) mod permission;
mod printer;
mod prompt;
mod redial;
pub(super) mod stage;
#[cfg(test)]
mod tests;
mod typing;
mod watch;

#[cfg(test)]
mod switch_wire_tests;
