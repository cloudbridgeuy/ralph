use super::bar::RemoteBar;
use super::editor::{sent_style, upload_image_bytes};
use super::idle::lock;
use super::local::{apply_mute_reply, colored, help_text, mute_request};
use super::pane::{relayed, shown_on, wire_screen};
use super::printer::Printer;
use super::prompt::ConnectPrompt;
use super::stage::{shown, Paint};
use super::{cancel_sent_after_question, Refused, RemoteSession};
use crate::chat::editor::{build_queue_editor, edit_queue_draft_temp};
use crate::chat::keys::{drain_input, exit_for, read_whole_input, wait_settled, Step};
use crate::chat::mute::Alerts;
use crate::chat::pane::{Inbound, Panel, Side, SteerFailed, Steered};
use crate::chat::prompt::{dim_line, retry_interrupted, screen_columns, sent_echo};
use crate::chat::queue::{
    draft_with_queue, draft_with_typed, next_batch, on_exit, queued_marker, unsent, with_fix,
    Action, EditorExit, Queue, Queued,
};
use crate::chat::sent::SentStyle;
use crate::chat::session::{print_exit_notice, save_unsent};
use crate::chat::terminal::{poll_input, Input, PartialMode, POLL_MS};
use crate::chat::PROMPT_ROWS;
use crate::highlight::ThemeConfig;
use crate::signal;
use crate::warn::print_above_prompt;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_edit_mode::{resolve_edit_mode, EditMode};
use ralph_core::chat_pair::PairId;
use ralph_core::chat_runs::{lands, runs, Lands, Runs};
use ralph_core::chat_status::{route_input, EmptySubmit, Route};
use ralph_core::chat_thread::ThreadRef;
use ralph_core::chat_typed::{typed, Typed};
use ralph_core::serve_access::ConnectTarget;
use ralph_core::serve_remote::RemotePath;
use ralph_core::serve_supervisor::SHUTTING_DOWN;
use ralph_core::turn_event::TurnEvent;
use ralph_server::chat::serve_proto::{
    ClientMsg, SendTarget, ServerMsg, SessionMeta, Shows, StageForm, SteerTo,
};
use ralph_server::subprocess::OutputGate;
use ralph_server::warn::{notice, warn, warn_if_err};
use reedline::{EditCommand, ExternalPrinter, History, Reedline, Signal};
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::error::Error;
use std::io::IsTerminal;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

const DRAFT_ROWS_FAILED: &str = "Failed to update the queued draft on screen";
const QUESTION: &str = "A question is waiting. It shows when you leave this line.";
const TURN_ENDED: &str = "The turn ended. Its reply shows when you leave this line.";

#[derive(Clone)]
pub(super) struct Desk {
    gate: Arc<OutputGate>,
    mode: EditMode,
    sent: SentStyle,
    tty: bool,
    prefixes: bool,
    editor: Vec<String>,
    target: ConnectTarget,
    pair: Option<PairId>,
    alerts: Alerts,
    meta: Option<SessionMeta>,
    printer: Arc<dyn Printer>,
}

#[derive(Clone)]
struct Watch {
    done: Arc<AtomicBool>,
    interrupt: Arc<AtomicBool>,
    cancel: CancelToken,
    thread: Option<ThreadRef>,
    pane: Option<Arc<ConnectPrompt>>,
}

struct Listener {
    watch: Watch,
    queue: JoinHandle<Queue>,
    _mode: PartialMode,
}

#[derive(Default)]
pub(super) struct Typing {
    pub(super) desk: Option<Desk>,
    pub(super) link: Option<Panel>,
    running: Cell<bool>,
    listener: RefCell<Option<Listener>>,
    queue: RefCell<Queue>,
    pub(super) target: RefCell<SendTarget>,
    pub(super) queued: Cell<bool>,
    pub(super) stopped: Cell<bool>,
    pub(super) steered: Cell<Steered>,
    sent: RefCell<Vec<String>>,
}

fn batch(mut entries: Vec<Queued>) -> Option<(Queued, Vec<Queued>)> {
    let runs_alone = |entry: &Queued| entry.line.trim_start().starts_with(['/', '@']);
    let size = match entries.iter().position(runs_alone) {
        Some(0) => 1,
        Some(first) => first,
        None => entries.len(),
    };
    let commands = entries.split_off(size);
    let same_target = entries.first().map_or(0, |first| {
        entries
            .iter()
            .take_while(|entry| entry.target == first.target)
            .count()
    });
    let other_targets = entries.split_off(same_target);
    next_batch(entries).map(|(sent, mut rest)| {
        rest.extend(other_targets);
        rest.extend(commands);
        (sent, rest)
    })
}

fn no_slot(Refused(refusal): &Refused) -> bool {
    refusal.ends_with(" is busy") || refusal == SHUTTING_DOWN
}

fn aside_title(request: &ClientMsg) -> Option<String> {
    match request {
        ClientMsg::Command { line, .. } => Some(line.clone()),
        ClientMsg::Stage { form, .. } => Some(
            match form {
                StageForm::View => "/stage",
                StageForm::Raw => "/stage raw",
            }
            .to_string(),
        ),
        _ => None,
    }
}

fn types_during(request: &ClientMsg) -> bool {
    matches!(request, ClientMsg::Send { .. } | ClientMsg::Inbox { .. })
}

impl Desk {
    fn print(&self, request: &ClientMsg, landing: Lands) {
        let title = aside_title(request);
        match RemoteSession::side(&self.target, request) {
            Ok(ServerMsg::Screen(screen)) => {
                self.said(landing, screen.for_terminal(self.tty), title)
            }
            Ok(ServerMsg::Done { message } | ServerMsg::Error { message }) => {
                self.printer.line(&message)
            }
            Ok(ServerMsg::Stage { reply }) => {
                let text = shown(reply, screen_columns(), &Paint::detect(self.tty));
                self.said(landing, &text, title)
            }
            Ok(_) => warn("ralph serve did not answer the command"),
            Err(error) => warn(format!("Failed to run the command: {error}")),
        }
    }

    fn said(&self, landing: Lands, text: &str, title: Option<String>) {
        let screen = wire_screen(text, title);
        if landing == Lands::Prompt
            || !shown_on(&self.target, self.pair.as_ref(), screen, Shows::Result)
        {
            self.printer.line(&text);
        }
    }

    fn at_once(&self, line: &str, thread: Option<ThreadRef>) -> Option<ClientMsg> {
        match route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new()) {
            Route::Answer(Ok(args)) => Some(ClientMsg::Answer {
                thread,
                worker: args.worker,
                request: args.request,
                option: args.option,
            }),
            route if route.runs_mid_turn() && runs(&route) == Runs::Command => {
                Some(ClientMsg::Command {
                    thread,
                    line: line.to_string(),
                    width: u16::try_from(screen_columns()).unwrap_or(u16::MAX),
                    links: crate::render::stdout_links(self.tty),
                })
            }
            _ => None,
        }
    }

    fn skills(&self) -> &[String] {
        self.meta.as_ref().map_or(&[], |meta| &meta.skills)
    }

    fn local_reply(&self, route: &Route) -> Option<String> {
        match route {
            Route::Help(topic) => Some(help_text(topic.as_ref(), self.meta.as_ref())),
            Route::Mute(command) => {
                let reply = match mute_request(command.clone()) {
                    Ok(op) => match RemoteSession::side(&self.target, &ClientMsg::Mute { op }) {
                        Ok(msg) => apply_mute_reply(&self.alerts, op, msg),
                        Err(error) => format!("Failed to update mute: {error}"),
                    },
                    Err(reply) => reply,
                };
                Some(format!("{reply}\n"))
            }
            Route::Mistyped(typo) => Some(format!("{}\n", typo.notice())),
            _ => None,
        }
    }

    fn show_reply(&self, reply: &str, landing: Lands) {
        if landing == Lands::Prompt
            || !relayed(&self.target, self.pair.as_ref(), reply, Shows::Result)
        {
            self.printer.text(&reply);
        }
    }

    fn listen(&self, mut queue: Queue, watch: &Watch) -> Queue {
        let kept = std::mem::take(&mut queue.typed);
        let shown = watch.pane.is_some();
        let mut seed = (shown || !kept.is_empty()).then_some(kept);
        loop {
            if let Some(text) = seed.take_if(|_| !watch.interrupt.load(Ordering::SeqCst)) {
                let (next, closed) = self.edit(queue, text, watch);
                queue = next;
                if closed {
                    break;
                }
                let fix = std::mem::take(&mut queue.typed);
                seed = (shown || !fix.is_empty()).then_some(fix);
                continue;
            }
            if watch.done.load(Ordering::SeqCst) {
                break;
            }
            match poll_input(POLL_MS) {
                Input::Idle => continue,
                Input::Closed => break,
                Input::Ready => {}
            }
            let bytes = read_whole_input();
            if bytes.is_empty() {
                break;
            } else if let Typed::Open(text) = typed(&bytes) {
                seed = Some(text);
            }
        }
        queue.typed.push_str(&seed.unwrap_or_default());
        queue
    }

    fn edit(&self, mut queue: Queue, seed: String, watch: &Watch) -> (Queue, bool) {
        self.gate.pause();
        wait_settled(&self.gate);
        let printer = ExternalPrinter::new(PROMPT_ROWS);
        print_above_prompt(Some(printer.sender()));
        let mut editor = build_queue_editor(self.mode, self.sent)
            .with_break_signal(Arc::clone(&watch.interrupt))
            .with_external_printer(printer);
        if let Some(pane) = watch.pane.clone() {
            let repaint = editor.repaint_signal();
            let mut shown = pane.bar_line();
            editor = editor.with_idle_callback(Box::new(move || {
                let line = pane.bar_line();
                if line != shown {
                    shown = line;
                    repaint.request_repaint();
                }
            }));
        }
        editor.run_edit_commands(&[EditCommand::InsertString(seed)]);
        let plain = ConnectPrompt::new(self.prefixes);
        let prompt = watch.pane.as_deref().unwrap_or(&plain);
        let exit = self.read_exit(&mut editor, prompt);
        print_above_prompt(None);
        let Ok(exit) = exit.map_err(|draft| queue.typed = draft) else {
            return (queue, true);
        };
        let (immediate, request, landing) = match &exit {
            EditorExit::Submitted(line) if !watch.done.load(Ordering::SeqCst) => {
                let route = route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new())
                    .allowing(self.skills());
                let landing = lands(&route);
                let immediate = self.local_reply(&route);
                queue = with_fix(queue, &route);
                let request = match immediate {
                    Some(_) => None,
                    None => self.at_once(line, watch.thread.clone()),
                };
                (immediate, request, landing)
            }
            _ => (None, None, Lands::Prompt),
        };
        let closed = exit == EditorExit::Closed;
        let submitted = matches!(exit, EditorExit::Submitted(_));
        let waiting = queue.entries.len();
        let (queue, action) = match request.is_some() || immediate.is_some() {
            true => (queue, Action::Resume),
            false => on_exit(
                queue,
                exit,
                watch
                    .thread
                    .clone()
                    .map_or(SendTarget::Main, SendTarget::Thread),
            ),
        };
        if let Some(marker) = queued_marker(waiting, &queue).filter(|_| submitted) {
            warn_if_err(editor.erase_suspended_prompt(), DRAFT_ROWS_FAILED);
            self.printer.text(&dim_line(&marker, colored(self.tty)));
        } else if submitted {
            warn_if_err(editor.leave_suspended_prompt(), DRAFT_ROWS_FAILED);
        }
        if let Some(request) = request {
            self.print(&request, landing);
        }
        if let Some(reply) = immediate {
            self.show_reply(&reply, landing);
        }
        self.gate.resume();
        if action == Action::Cancel {
            watch.cancel.cancel();
        }
        (queue, closed)
    }

    fn read_exit(
        &self,
        editor: &mut Reedline,
        prompt: &ConnectPrompt,
    ) -> Result<EditorExit, String> {
        loop {
            let signal = match retry_interrupted(|| editor.read_line(prompt)) {
                Ok(Signal::ExternalBreak(draft)) => return Err(draft),
                Ok(signal) => signal,
                Err(_) => return Ok(EditorExit::Closed),
            };
            match exit_for(signal, editor.current_buffer_contents()) {
                Step::Exit(exit) => return Ok(exit),
                Step::ClearDraft => editor.run_edit_commands(&[EditCommand::Clear]),
                Step::OpenEditor => {
                    let edited = edit_queue_draft_temp(editor, &self.editor);
                    warn_if_err(edited, "Editor failed");
                }
                Step::Continue => {}
            }
        }
    }
}

impl Side for Desk {
    fn settle(&self, route: &Route, line: &str, thread: Option<ThreadRef>) -> bool {
        let route = &route.clone().allowing(self.skills());
        let landing = lands(route);
        if let Some(reply) = self.local_reply(route) {
            self.show_reply(&reply, landing);
            return true;
        }
        let request = matches!(route, Route::Answer(Ok(_)))
            .then(|| self.at_once(line, thread))
            .flatten();
        request.is_some_and(|request| {
            self.print(&request, landing);
            true
        })
    }

    fn send(&self, msg: ClientMsg, landing: Lands) {
        self.print(&msg, landing);
    }

    fn reprint(&self, thread: Option<ThreadRef>) -> String {
        let request = ClientMsg::Reprint {
            thread,
            nth: NonZeroUsize::MIN,
        };
        match RemoteSession::side(&self.target, &request) {
            Ok(ServerMsg::Reprint { reprint }) => reprint.markdown,
            _ => String::new(),
        }
    }

    fn upload(&self, thread: Option<ThreadRef>, bytes: &[u8]) -> Result<RemotePath, String> {
        upload_image_bytes(&self.target, thread, bytes)
    }

    fn steer(&self, pair: &PairId, to: SteerTo) -> Result<(), SteerFailed> {
        let request = ClientMsg::Steer {
            pair: pair.clone(),
            to,
        };
        match RemoteSession::side(&self.target, &request) {
            Ok(ServerMsg::Done { .. }) => Ok(()),
            Ok(ServerMsg::SteerRefused { refused }) => Err(SteerFailed::Refused(refused)),
            _ => Err(SteerFailed::Lost),
        }
    }
}

impl Typing {
    fn open(&self, watch: Watch) {
        if let Some(link) = &self.link {
            let queue = self.queue.take();
            let _ = link.to.send(Inbound::Turn {
                cancel: watch.cancel,
                queue,
                on: watch.thread,
            });
            self.running.set(true);
            return;
        }
        let is_tty = std::io::stdin().is_terminal();
        let mode = is_tty.then(PartialMode::enter).flatten();
        let Some((desk, mode)) = self.desk.clone().zip(mode) else {
            return;
        };
        let queue = self.queue.take();
        let seen = watch.clone();
        self.listener.replace(Some(Listener {
            watch,
            queue: thread::spawn(move || desk.listen(queue, &seen)),
            _mode: mode,
        }));
    }

    fn ended(&self) -> bool {
        if let Some(link) = self.link.as_ref().filter(|_| self.running.take()) {
            let (reply, handback) = sync_channel(1);
            let _ = link.to.send(Inbound::TurnEnded(reply));
            let handback = handback.recv().unwrap_or_default();
            self.queue.replace(handback.queue);
            self.steered.set(handback.steered);
        }
        false
    }

    pub(super) fn close(&self, wait: Option<&str>, stop: impl Fn() -> bool) -> bool {
        if self.link.is_some() {
            return self.ended();
        }
        let Some(listener) = self.listener.take() else {
            return false;
        };
        listener.watch.done.store(true, Ordering::SeqCst);
        let mut unsaid = wait;
        while !listener.queue.is_finished() {
            if let Some(text) = unsaid.take_if(|_| self.is_open()) {
                notice(text);
            }
            if wait.is_none() || stop() || signal::is_terminated() {
                listener.watch.interrupt.store(true, Ordering::SeqCst);
            }
            thread::sleep(Duration::from_millis(10));
        }
        let mut queue = listener.queue.join().unwrap_or_default();
        queue.typed.push_str(&drain_input());
        let typing = !queue.typed.is_empty();
        self.queue.replace(queue);
        if let Some(desk) = &self.desk {
            desk.gate.resume();
        }
        typing
    }

    fn is_open(&self) -> bool {
        self.desk.as_ref().is_some_and(|desk| desk.gate.is_paused())
    }

    pub(super) fn noted<T>(
        &self,
        result: Result<T, Box<dyn Error>>,
        line: &str,
    ) -> Result<T, Box<dyn Error>> {
        result.inspect_err(|error| {
            self.stopped.set(true);
            if error.downcast_ref().is_some_and(no_slot) {
                self.give_back(line);
            }
        })
    }

    fn hold_lines_after(&self, waiting: usize) {
        let mut queue = self.queue.borrow_mut();
        queue.held |= queue.entries.len() > waiting || !queue.typed.is_empty();
    }

    pub(super) fn give_back(&self, line: &str) {
        self.stopped.set(true);
        if self.queued.get() {
            let target = self.target.borrow().clone();
            self.queue.borrow_mut().entries.insert(
                0,
                Queued {
                    target,
                    line: line.to_string(),
                },
            );
        }
    }

    pub(super) fn note_sent(&self, line: String) {
        self.sent.borrow_mut().push(line);
    }

    pub(super) fn drain_sent(&self) -> Vec<String> {
        self.sent.take()
    }

    pub(super) fn leftover(&self) -> Vec<String> {
        unsent(&self.queue.take())
    }

    pub(super) fn save_sent(&self, history: &mut dyn History) {
        save_unsent(history, &self.sent.take());
    }

    pub(super) fn save_unsent(&self, history: &mut dyn History) {
        self.save_sent(history);
        let lost = unsent(&self.queue.take());
        let saved = save_unsent(history, &lost) & history.sync().is_ok();
        print_exit_notice(lost.len(), saved);
    }
}

impl RemoteSession {
    pub(super) fn desk(&self, gate: Arc<OutputGate>, prefixes: bool) -> Desk {
        let theme = ThemeConfig::from_config_and_env();
        Desk {
            gate,
            mode: resolve_edit_mode(self.config.chat.edit_mode.as_deref()).0,
            sent: sent_style(&theme, colored(self.stdout_is_tty)),
            tty: self.stdout_is_tty,
            prefixes,
            editor: self.editor.clone(),
            target: self.target.clone(),
            pair: self.pair.clone(),
            alerts: self.alert.clone(),
            meta: lock(&self.stream).meta.clone(),
            printer: Arc::clone(&self.printer),
        }
    }

    pub(super) fn type_during(&self, request: &ClientMsg, cancel: &CancelToken) {
        if types_during(request) {
            let prefixes = self.typing.desk.as_ref().is_some_and(|desk| desk.prefixes);
            let bar = self.pair.as_ref().map(|_| RemoteBar::during_turn(self));
            let pane = bar.map(|bar| Arc::new(ConnectPrompt::new(prefixes).with_bar(bar)));
            self.watch(cancel, pane);
        }
    }

    fn listen(&self, cancel: &CancelToken) {
        self.watch(cancel, None);
    }

    fn watch(&self, cancel: &CancelToken, pane: Option<Arc<ConnectPrompt>>) {
        self.typing.open(Watch {
            done: Arc::default(),
            interrupt: Arc::default(),
            cancel: cancel.clone(),
            thread: self.attached.borrow().clone(),
            pane,
        });
    }

    pub(super) fn turn_end_wait(&self, replied: bool) -> Option<&'static str> {
        (replied && self.pair.is_none()).then_some(TURN_ENDED)
    }

    fn leave_line(&self, cancel: &CancelToken, dropped: impl Fn() -> bool) {
        let typing = self.pair.is_some() && self.typing.close(None, &dropped);
        if typing && !dropped() && !signal::is_terminated() {
            self.listen(cancel);
        }
        while self.typing.close(Some(QUESTION), &dropped) && !dropped() && !signal::is_terminated()
        {
            self.listen(cancel);
        }
    }

    pub(super) fn asking_outside_a_turn<T>(
        &self,
        cancel: &CancelToken,
        question: impl FnOnce() -> T,
    ) -> Option<T> {
        self.listen(cancel);
        self.leave_line(cancel, || cancel.is_cancelled());
        let answered = (!cancel.is_cancelled()).then(question);
        if cancel.is_cancelled() {
            self.typing.stopped.set(true);
        }
        answered
    }

    pub(super) fn asking<T>(
        &self,
        (request, cancel): (&ClientMsg, &CancelToken),
        sent: &mut bool,
        question: impl FnOnce() -> T,
    ) -> Option<T> {
        let was_sent = *sent;
        let dropped = || cancel.is_cancelled() && !was_sent;
        if types_during(request) {
            self.leave_line(cancel, dropped);
        } else {
            let waiting = self.typing.queue.borrow().entries.len();
            self.listen(cancel);
            self.leave_line(cancel, dropped);
            self.typing.hold_lines_after(waiting);
        }
        let tripped_before = cancel.is_cancelled();
        let answered = (!dropped() && !signal::is_terminated()).then(question);
        *sent = cancel_sent_after_question(*sent, tripped_before, cancel.is_cancelled());
        self.type_during(request, cancel);
        answered
    }

    pub(super) fn quiet_spinner(&self) {
        if self.typing.is_open() {
            self.sink.emit(TurnEvent::Idle);
        }
    }

    pub(super) fn next_queued(&self) -> Option<Queued> {
        self.take_queued(true)
    }

    pub(super) fn queued_to_draft(&self) {
        self.take_queued(false);
    }

    fn take_queued(&self, send: bool) -> Option<Queued> {
        let queue = self.typing.queue.take();
        if queue.entries.is_empty() && queue.typed.is_empty() {
            return None;
        }
        self.auto_hold.take();
        let stopped = self.typing.stopped.get();
        let draft = self.prefill.take().filter(|_| stopped);
        let ready = send && !(queue.held || stopped);
        let Some((sent, entries)) = batch(queue.entries.clone()).filter(|_| ready) else {
            let draft = draft_with_queue(draft, &queue.entries);
            *self.prefill.borrow_mut() = draft_with_typed(draft, &queue.typed);
            return None;
        };
        self.typing.queue.replace(Queue { entries, ..queue });
        if self.typing.link.is_none() {
            let style = self.typing.desk.as_ref().map(|desk| desk.sent);
            let echo = sent_echo("", "", "", &sent.line, style.unwrap_or_default());
            self.printer.text(&echo);
        }
        self.typing.sent.borrow_mut().push(sent.line.clone());
        Some(sent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mid_turn_command_uses_client_links() {
        for tty in [true, false] {
            let (mut session, _server) = super::super::tests::pair_session(Duration::from_secs(5));
            session.stdout_is_tty = tty;
            let desk = session.desk(Arc::new(OutputGate::new()), false);
            let request = desk.at_once("/workers", None);
            assert!(
                matches!(request, Some(ClientMsg::Command { thread: None, line, links, .. })
                if line == "/workers" && links == crate::render::stdout_links(tty))
            );
        }
    }

    #[test]
    fn a_message_queued_mid_turn_goes_to_its_own_thread_after_a_switch() {
        let (session, _server) = super::super::tests::pair_session(Duration::from_secs(5));
        session.typing.queue.replace(Queue {
            entries: vec![Queued {
                target: SendTarget::Main,
                line: "for main".to_string(),
            }],
            ..Queue::default()
        });
        *session.attached.borrow_mut() = ThreadRef::parse("elyx").ok();
        assert_eq!(
            session.next_queued(),
            Some(Queued {
                target: SendTarget::Main,
                line: "for main".to_string()
            })
        );
        assert_eq!(session.prefill.take(), None);
    }

    #[test]
    fn a_command_is_a_batch_of_its_own() {
        let entries = ["a", "b", "/inbox", "@w1 c", "!ls", "d"]
            .map(Queued::attached)
            .into();
        let batches: Vec<String> = drain(entries).into_iter().map(|q| q.line).collect();
        assert_eq!(batches, ["a\n\nb", "/inbox", "@w1 c", "!ls", "d"]);
    }

    fn drain(mut entries: Vec<Queued>) -> Vec<Queued> {
        let mut batches = Vec::new();
        while let Some((sent, rest)) = batch(entries) {
            batches.push(sent);
            entries = rest;
        }
        batches
    }

    #[test]
    fn a_batch_never_mixes_targets() {
        let thread = ThreadRef::parse("elyx").unwrap();
        let entries = vec![
            Queued {
                target: SendTarget::Main,
                line: "a".into(),
            },
            Queued {
                target: SendTarget::Main,
                line: "b".into(),
            },
            Queued {
                target: SendTarget::Thread(thread.clone()),
                line: "c".into(),
            },
        ];
        assert_eq!(
            drain(entries),
            [
                Queued {
                    target: SendTarget::Main,
                    line: "a\n\nb".into()
                },
                Queued {
                    target: SendTarget::Thread(thread),
                    line: "c".into()
                },
            ]
        );
    }

    #[test]
    fn a_refused_queued_line_keeps_the_lines_behind_it() {
        let entries = ["/threads ls", "after"].map(Queued::attached).into();
        let batches: Vec<String> = drain(entries).into_iter().map(|q| q.line).collect();
        assert_eq!(batches, ["/threads ls", "after"]);
    }

    #[test]
    fn a_line_refused_mid_turn_is_answered_here() {
        let (session, _server) = super::super::tests::pair_session(Duration::from_secs(5));
        let desk = session.desk(Arc::new(OutputGate::new()), false);
        let route = route_input("/threads ls", 0, &EmptySubmit::default(), &BTreeSet::new());
        let reply = desk.local_reply(&route).unwrap_or_default();
        assert!(reply.starts_with("Unknown command /threads. Did you mean /thread?\n"));
        assert!(reply.ends_with('\n'));
    }

    #[test]
    fn a_skill_close_to_a_command_waits_for_the_turn() {
        let (session, _server) = super::super::tests::pair_session(Duration::from_secs(5));
        let store = std::path::Path::new("/hostA/store");
        lock(&session.stream).meta = Some(SessionMeta {
            store: RemotePath::from_path(store).unwrap(),
            store_key: ralph_core::chat_socket::StoreKey::of(store),
            config_path: RemotePath::from_path(store).unwrap(),
            skills: vec!["threads".to_string()],
        });
        let desk = session.desk(Arc::new(OutputGate::new()), false);
        let settled = |line| {
            let route = route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new());
            desk.settle(&route, line, None)
        };
        assert!(!settled("/threads ls"));
        assert!(settled("/workersx"));
    }
}
