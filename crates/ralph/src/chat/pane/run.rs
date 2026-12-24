use super::commands::{CommandOut, CommandSink, Typed};
use super::complete::complete;
use super::draw::{draw, search_area, Chrome};
use super::editor;
use super::input::Input;
use super::keys::{dispatch, paste_text, read_key, KeyRoute};
use super::link::{
    Handback, Inbound, Outbound, Panel, QuestionId, QuestionText, Setup, Side, Steered,
};
use super::paste::paste;
use super::status::{Boxed, Running};
use super::term::Screen;
use crate::chat::queue::{on_exit, Action, EditorExit, Queue};
use crate::clipboard::read_image_bytes;
use crossterm::event::{
    self, Event as TerminalEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
};
use ralph_core::cancel::CancelToken;
use ralph_core::chat_draft::{editor_prefill, Draft};
use ralph_core::chat_pair::{attached_outputs, info_text, output_toast, PairInfo};
use ralph_core::chat_pane::{
    mid_turn, pane_action, step, Activity, Effect, Event, MidTurn, Pane, PaneAction, PaneInput,
    PaneKey, Recall, Resume, Size, ToastLine,
};
use ralph_core::chat_runs::Lands;
use ralph_core::chat_status::{priority_footer, route_input, EmptySubmit, Route, Status};
use ralph_core::chat_surf::Place;
use ralph_core::chat_thread::ThreadRef;
use ralph_server::chat::serve_proto::{ClientMsg, SendTarget, SteerTo};
use std::collections::{BTreeSet, VecDeque};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::thread::{self};
use std::time::{Duration, Instant};

fn asks_info(line: &str) -> bool {
    route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new()) == Route::Info
}

fn fixed_input(route: &Route) -> Option<Draft> {
    let Route::Mistyped(typo) = route else {
        return None;
    };
    Draft::parse(&typo.draft())
}

const TICK: Duration = Duration::from_millis(30);
const FALLBACK_SIZE: (u16, u16) = (80, 24);

struct Wired<'a>(&'a dyn Side);

impl CommandOut for Wired<'_> {
    fn command(&mut self, msg: ClientMsg, landing: Lands) {
        self.0.send(msg, landing);
    }
}

struct Shell {
    pane: Pane,
    input: Input,
    recall: Recall,
    awaiting_thread: bool,
    #[cfg(not(test))]
    screen: Screen,
    #[cfg(test)]
    screen: tests::TestResource<Screen>,
    #[cfg(not(test))]
    setup: Setup,
    #[cfg(test)]
    setup: tests::TestResource<Setup>,
    boxed: Boxed,
    cancel: Option<CancelToken>,
    turn_on: Option<ThreadRef>,
    steered: bool,
    watching: bool,
    merging: Option<(String, Instant)>,
    queue: Queue,
    outputs: Option<usize>,
    question: Option<(QuestionId, QuestionText)>,
    out: Sender<Outbound>,
    stop: Arc<AtomicBool>,
}

pub(in crate::chat) fn open(
    setup: Setup,
    to: Sender<Inbound>,
    inbound: Receiver<Inbound>,
) -> io::Result<Panel> {
    let screen = Screen::enter()?;
    let (columns, rows) = crossterm::terminal::size().unwrap_or(FALLBACK_SIZE);
    let (out, from) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    #[cfg(test)]
    let (screen, setup) = (
        tests::TestResource(Some(screen)),
        tests::TestResource(Some(setup)),
    );
    let shell = Shell {
        pane: Pane::new(Size { columns, rows }),
        input: Input::new(setup.mode),
        recall: Recall::new(setup.history.clone()),
        awaiting_thread: false,
        screen,
        setup,
        boxed: Boxed::default(),
        cancel: None,
        turn_on: None,
        steered: false,
        watching: false,
        merging: None,
        queue: Queue::default(),
        outputs: None,
        question: None,
        out,
        stop: Arc::clone(&stop),
    };
    let shell = Some(thread::spawn(move || shell.run(&inbound)));
    Ok(Panel {
        to,
        from,
        stop,
        shell,
        next_question: std::cell::Cell::new(0),
        quit: std::cell::Cell::new(false),
    })
}

impl Shell {
    fn run(mut self, inbound: &Receiver<Inbound>) {
        while !self.stop.load(Ordering::SeqCst) {
            loop {
                match inbound.try_recv() {
                    Ok(msg) => self.inbound(msg),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            self.notices();
            self.watch_outputs();
            if event::poll(TICK).unwrap_or(false) {
                match event::read() {
                    Ok(TerminalEvent::Key(key)) if key.kind == KeyEventKind::Press => self.key(key),
                    Ok(TerminalEvent::Paste(text)) => {
                        self.pane.kept.close();
                        paste_text(&mut self.input, &mut self.recall, &text);
                    }
                    Ok(TerminalEvent::Resize(columns, rows)) => {
                        self.apply(vec![Event::Resized(Size { columns, rows })]);
                    }
                    _ => {}
                }
            }
            self.apply(vec![Event::Tick]);
            self.paint();
        }
    }

    fn inbound(&mut self, msg: Inbound) {
        match msg {
            Inbound::Event(event) => self.apply(vec![event]),
            Inbound::HoldStarted(cancel) => {
                if matches!(self.pane.activity, Activity::Idle) {
                    self.cancel = Some(cancel);
                    self.apply(vec![Event::HoldStarted]);
                }
            }
            Inbound::Draft(text) => {
                if let Some(draft) = Draft::parse(&text)
                    .filter(|_| self.draft_is_empty() && self.recall.preview().is_none())
                {
                    self.pane.kept.close();
                    self.input.reset(draft.as_str());
                    self.recall.end_walk();
                }
            }
            Inbound::History(lines) => {
                if !self.awaiting_thread {
                    self.recall.load(lines);
                }
            }
            Inbound::Thread(trail) => {
                if self.awaiting_thread && self.setup.trail.thread() != trail.thread() {
                    return;
                }
                self.awaiting_thread = false;
                self.apply(vec![Event::HoldEnded]);
                if self.setup.trail.thread() != trail.thread() {
                    self.reset_for_thread();
                }
                self.setup.trail = trail;
            }
            Inbound::Ask {
                id,
                text,
                kind,
                hinted,
            } => {
                self.question = Some((id, text));
                self.recall.search(ralph_core::chat_pane::SearchKey::Cancel);
                let event = if hinted {
                    Event::Asked(kind)
                } else {
                    Event::AskedInReader(kind)
                };
                self.apply(vec![event]);
            }
            Inbound::Withdraw(id) => {
                if self
                    .question
                    .as_ref()
                    .is_some_and(|(current, _)| *current == id)
                {
                    self.question = None;
                    self.apply(vec![Event::Answered]);
                }
            }
            Inbound::Turn { cancel, queue, on } => {
                self.cancel = Some(cancel);
                self.turn_on = on;
                self.queue = queue;
                self.apply(vec![Event::TurnStarted]);
            }
            Inbound::TurnEnded(reply) => {
                self.apply(vec![Event::TurnEnded]);
                self.cancel = None;
                let steered = match std::mem::take(&mut self.steered) {
                    true => Steered::Tried(self.setup.trail.clone()),
                    false => Steered::Untouched,
                };
                let queue = std::mem::take(&mut self.queue);
                let _ = reply.send(Handback { queue, steered });
            }
            Inbound::Watching(watching) => self.watching = watching,
            Inbound::Merging(text) => self.merging = text.map(|text| (text, Instant::now())),
        }
    }

    fn notices(&mut self) {
        let rows: Vec<String> = self.setup.rows.try_iter().collect();
        let events = rows
            .iter()
            .filter_map(|row| self.boxed.row(row))
            .map(Event::Notice)
            .collect();
        self.apply(events);
    }

    fn watch_outputs(&mut self) {
        let bar = (self.setup.facts)();
        let now = attached_outputs(
            &self.setup.pair,
            bar.as_ref().and_then(|bar| bar.pair.as_ref()),
        );
        let toast = output_toast(self.outputs, now).and_then(|text| ToastLine::first_line(&text));
        self.outputs = now.or(self.outputs);
        self.apply(toast.map(Event::Passing).into_iter().collect());
    }

    fn apply(&mut self, events: Vec<Event>) {
        let mut todo: VecDeque<Event> = events.into();
        while let Some(event) = todo.pop_front() {
            if matches!(event, Event::HoldEnded) && matches!(self.pane.activity, Activity::Holding)
            {
                self.cancel = None;
            }
            let blank = Pane::new(self.pane.size);
            let (pane, effects) = step(
                std::mem::replace(&mut self.pane, blank),
                event,
                Instant::now(),
            );
            self.pane = pane;
            for effect in effects {
                todo.extend(self.effect(effect));
            }
        }
    }

    fn effect(&mut self, effect: Effect) -> Vec<Event> {
        match effect {
            Effect::SetDraft(draft) => {
                self.input.reset(draft.as_str());
                self.recall.end_walk();
                Vec::new()
            }
            Effect::Suspend => self.edit(),
            Effect::Draw | Effect::Command(_) | Effect::Switch(_) => Vec::new(),
        }
    }

    fn edit(&mut self) -> Vec<Event> {
        let reply = self.setup.side.reprint(self.setup.trail.thread());
        let prefill = editor_prefill(&reply, self.input.text());
        let argv = self.setup.editor.clone();
        self.screen
            .suspend(|| editor::run(&argv, &prefill))
            .unwrap_or_else(|error| editor::failure(format!("terminal failed: {error}")))
    }

    fn paint(&mut self) {
        let columns = self.pane.size.columns;
        let bar = (self.setup.facts)();
        let (running, footer) = match &self.merging {
            Some((text, started)) => (
                Some(Running::Merging {
                    seconds: started.elapsed().as_secs(),
                }),
                priority_footer(text, usize::from(columns), self.input.mode()),
            ),
            None => {
                let running = (self.turn_runs() || self.watching).then_some(Running::Turn {
                    queued: self.queue.entries.len(),
                });
                let facts = bar.clone().map(Status::from).unwrap_or_default();
                (running, self.pane.footer(&facts, self.input.mode()))
            }
        };
        let status = self.setup.status.line(bar.as_ref(), running, columns);
        let chrome = Chrome {
            status: &status,
            footer: &footer,
            colors: &self.setup.status.colors,
            leading: self.setup.status.leading,
        };
        let search = self
            .recall
            .preview()
            .map(|(query, hit)| search_area(query, hit));
        let view = search.as_ref().unwrap_or_else(|| self.input.view());
        let _ = self
            .screen
            .draw(|frame| draw(frame, &self.pane, &chrome, view));
    }

    fn turn_runs(&self) -> bool {
        matches!(
            self.pane.activity,
            Activity::TurnRunning
                | Activity::Asking {
                    resume: Resume::TurnRunning,
                    ..
                }
        )
    }

    fn reset_for_thread(&mut self) {
        let text = self
            .recall
            .held()
            .unwrap_or_else(|| self.input.text())
            .to_string();
        self.recall.switch_thread();
        self.input.reset(&text);
    }

    fn draft_is_empty(&self) -> bool {
        self.input.text().chars().all(|ch| ch == '\n')
    }

    fn target(&self) -> SendTarget {
        self.setup
            .trail
            .thread()
            .map_or(SendTarget::Main, SendTarget::Thread)
    }

    fn key(&mut self, key: KeyEvent) {
        if read_key(&mut self.pane, &mut self.recall, key) {
            return;
        }
        if let KeyCode::Char(ch) = key.code {
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && pane_action(PaneInput::Text, self.pane.activity, self.draft_is_empty())
                    == PaneAction::Answer
            {
                self.answer(Some(ch.to_string()));
                return;
            }
        }
        let route = if matches!(self.pane.activity, Activity::Asking { .. }) {
            self.input.key(key, &mut self.recall)
        } else {
            dispatch(&mut self.input, &mut self.recall, key)
        };
        match route {
            KeyRoute::None => {}
            KeyRoute::Submit => self.action(PaneInput::Submit),
            KeyRoute::Interrupt => self.action(PaneInput::Interrupt),
            KeyRoute::Eof => self.action(PaneInput::Eof),
            KeyRoute::DismissToast => self.apply(vec![Event::Key(PaneKey::DismissPassing)]),
            KeyRoute::OpenEditor => self.apply(vec![Event::OpenEditor]),
            KeyRoute::PasteImage => self.paste_image(),
            KeyRoute::Complete => {
                let completer = (self.setup.completer)(self.setup.trail.thread());
                let event = complete(&mut self.input, &completer);
                self.recall.edited(self.input.text());
                self.apply(event.into_iter().collect());
            }
        }
    }

    fn action(&mut self, key: PaneInput) {
        match pane_action(key, self.pane.activity, self.draft_is_empty()) {
            PaneAction::Clear => {
                self.input.reset("");
                self.recall.end_walk();
            }
            PaneAction::Decline => self.answer(None),
            PaneAction::Cancel => {
                let queue = std::mem::take(&mut self.queue);
                let (queue, action) = on_exit(queue, EditorExit::Cancelled, self.target());
                self.queue = queue;
                if let Some(cancel) = self.cancel.as_ref().filter(|_| action == Action::Cancel) {
                    cancel.cancel();
                }
            }
            PaneAction::Detach => {
                let _ = self.out.send(Outbound::Quit);
            }
            action @ (PaneAction::AnswerDraft | PaneAction::MidTurn | PaneAction::Send) => {
                self.submit(action);
            }
            PaneAction::Ignore | PaneAction::Edit | PaneAction::Answer => {}
        }
    }

    fn answer(&mut self, answer: Option<String>) {
        let Some((id, _)) = self.question.as_ref() else {
            return;
        };
        let id = *id;
        if answer
            .as_deref()
            .is_some_and(ralph_core::chat_pair::asks_again)
        {
            self.pane.kept.open(None);
            if self.pane.question_was_relayed() {
                let _ = self.out.send(Outbound::Answer { id, answer });
            }
            return;
        }
        let _ = self.out.send(Outbound::Answer { id, answer });
        self.question = None;
        self.apply(vec![Event::Answered]);
    }

    fn submit(&mut self, action: PaneAction) {
        let line = self.input.text().to_string();
        if line.trim().is_empty() {
            return;
        }
        self.input.reset("");
        self.recall.end_walk();
        if action != PaneAction::AnswerDraft {
            self.recall.record(&line);
        }
        match action {
            PaneAction::AnswerDraft => self.answer(Some(line)),
            _ if asks_info(&line) => {
                let info = self.info();
                self.pane.kept.open(Some(info));
            }
            PaneAction::MidTurn => self.mid_turn(&line),
            PaneAction::Send => {
                let _ = self.out.send(Outbound::Line(line));
            }
            _ => {}
        }
    }

    fn info(&self) -> String {
        let bar = (self.setup.facts)();
        let thread = self.setup.trail.thread().map(|name| name.to_string());
        info_text(&PairInfo {
            id: &self.setup.pair,
            target: &self.setup.target,
            facts: bar.as_ref().and_then(|bar| bar.pair.as_ref()),
            thread: thread.as_deref(),
        })
    }

    fn mid_turn(&mut self, line: &str) {
        let route = route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new());
        let is_surf = matches!(route, Route::Surf { .. });
        let route = route.retraced(self.setup.trail.earlier());
        if is_surf {
            if let Route::Switch {
                parsed: Err(refusal),
                ..
            } = &route
            {
                let toast = ToastLine::first_line(refusal);
                self.apply(toast.map(Event::Passing).into_iter().collect());
                return;
            }
        }
        if self
            .setup
            .side
            .settle(&route, line, self.setup.trail.thread())
        {
            if let Some(input) = fixed_input(&route) {
                self.input.reset(input.as_str());
            }
            return;
        }
        if let MidTurn::Steer(to) = mid_turn(&route, None, None) {
            return self.steer(to);
        }
        let target = self.target();
        let typed = Typed {
            line,
            target: &target,
        };
        let queue = std::mem::take(&mut self.queue);
        let wired = Wired(self.setup.side.as_ref());
        let mut sink = CommandSink::new(wired, self.pane.size.columns, self.setup.links);
        self.queue = sink.command(&route, &typed, self.turn_on.as_ref(), queue);
    }

    fn steer(&mut self, to: Option<ThreadRef>) {
        let request = to
            .clone()
            .map_or(SteerTo::Main, |name| SteerTo::Thread { name });
        let said = self.setup.side.steer(&self.setup.pair, request);
        self.steered = true;
        let text = match said {
            Ok(()) => {
                let named = to.as_ref().map_or("main".to_string(), ToString::to_string);
                self.apply(vec![Event::HoldEnded]);
                if self.setup.trail.thread() != to {
                    self.reset_for_thread();
                    self.awaiting_thread = true;
                }
                let to = to.map_or(Place::Main, Place::Thread);
                self.setup.trail = std::mem::take(&mut self.setup.trail).moved(to);
                format!("steered to {named}")
            }
            Err(failed) => failed.to_string(),
        };
        let toast = ToastLine::first_line(&text);
        self.apply(toast.map(Event::Passing).into_iter().collect());
    }

    fn paste_image(&mut self) {
        let thread = self.setup.trail.thread();
        let side = &self.setup.side;
        let event = paste(&mut self.input, read_image_bytes, |bytes| {
            side.upload(thread, bytes)
        });
        self.recall.edited(self.input.text());
        self.apply(event.into_iter().collect());
    }
}

#[cfg(test)]
mod tests {
    use super::{fixed_input, route_input, EmptySubmit};
    use std::collections::BTreeSet;

    pub(super) struct TestResource<T>(pub(super) Option<T>);

    impl<T> std::ops::Deref for TestResource<T> {
        type Target = T;

        fn deref(&self) -> &T {
            self.0.as_ref().expect("test resource unexpectedly used")
        }
    }

    impl<T> std::ops::DerefMut for TestResource<T> {
        fn deref_mut(&mut self) -> &mut T {
            self.0.as_mut().expect("test resource unexpectedly used")
        }
    }

    fn unhinted_question() -> (super::Shell, std::sync::mpsc::Receiver<super::Outbound>) {
        use super::*;
        use ralph_core::chat_edit_mode::EditMode;
        use ralph_core::chat_pair::QuestionKind;

        let (out, receiver) = channel();
        let mut shell = Shell {
            pane: Pane::new(Size {
                columns: 80,
                rows: 24,
            }),
            input: Input::new(EditMode::Emacs),
            recall: Recall::new(vec![]),
            awaiting_thread: false,
            screen: TestResource(None),
            setup: TestResource(None),
            boxed: Boxed::default(),
            cancel: None,
            turn_on: None,
            steered: false,
            watching: false,
            merging: None,
            queue: Queue::default(),
            outputs: None,
            question: None,
            out,
            stop: Arc::new(AtomicBool::new(false)),
        };
        shell.inbound(Inbound::Event(Event::Kept("permission question".into())));
        shell.inbound(Inbound::Ask {
            id: super::super::link::QuestionId(1),
            text: super::super::link::QuestionText::new("permission question"),
            kind: QuestionKind::YesNoAlways,
            hinted: false,
        });
        assert!(shell.pane.kept.is_open());
        shell.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!shell.pane.kept.is_open());
        (shell, receiver)
    }

    #[test]
    fn hold_token_respects_activity_and_late_end_preserves_turn() {
        use super::*;
        let (mut shell, _) = unhinted_question();
        let ignored = CancelToken::default();
        shell.inbound(Inbound::HoldStarted(ignored.clone()));
        assert!(shell.cancel.is_none());
        shell.inbound(Inbound::Event(Event::Answered));
        assert!(matches!(shell.pane.activity, Activity::Idle));
        let hold = CancelToken::default();
        shell.inbound(Inbound::HoldStarted(hold.clone()));
        assert!(matches!(shell.pane.activity, Activity::Holding));
        shell.cancel.as_ref().expect("hold token").cancel();
        assert!(hold.is_cancelled());
        assert!(!ignored.is_cancelled());
        shell.inbound(Inbound::Event(Event::HoldEnded));
        assert!(shell.cancel.is_none());
        let turn = CancelToken::default();
        shell.inbound(Inbound::Turn {
            cancel: turn.clone(),
            queue: Queue::default(),
            on: None,
        });
        shell.inbound(Inbound::Event(Event::HoldEnded));
        shell.cancel.as_ref().expect("turn token").cancel();
        assert!(turn.is_cancelled());
        assert!(!ignored.is_cancelled());
    }

    #[test]
    fn escape_keeps_the_unhinted_permission_hint() {
        use ralph_core::chat_pair::{pending_hint, QuestionKind};
        let (shell, _) = unhinted_question();
        assert_eq!(
            shell
                .pane
                .footer(&super::Status::default(), shell.input.mode()),
            pending_hint(QuestionKind::YesNoAlways)
        );
    }

    #[test]
    fn unhinted_permission_hint_outlasts_the_passing_message() {
        use ralph_core::chat_pair::{pending_hint, QuestionKind};
        use ralph_core::chat_pane::{step, Event, PASSING_LIFETIME};
        use std::time::Instant;
        let (mut shell, _) = unhinted_question();
        let (pane, _) = step(
            shell.pane.clone(),
            Event::Tick,
            Instant::now() + PASSING_LIFETIME,
        );
        shell.pane = pane;
        assert_eq!(
            shell
                .pane
                .footer(&super::Status::default(), shell.input.mode()),
            pending_hint(QuestionKind::YesNoAlways)
        );
        shell.key(super::KeyEvent::new(
            super::KeyCode::Char('n'),
            super::KeyModifiers::NONE,
        ));
        assert_ne!(
            shell
                .pane
                .footer(&super::Status::default(), shell.input.mode()),
            pending_hint(QuestionKind::YesNoAlways)
        );
    }

    #[test]
    fn unhinted_question_mark_reopens_without_sending_an_answer() {
        use ralph_core::chat_pair::QuestionKind;
        use ralph_core::chat_pane::Activity;
        use std::sync::mpsc::TryRecvError;
        let (mut shell, receiver) = unhinted_question();
        shell.key(super::KeyEvent::new(
            super::KeyCode::Char('?'),
            super::KeyModifiers::NONE,
        ));
        assert!(shell.pane.kept.is_open());
        assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));
        assert!(matches!(
            shell.pane.activity,
            Activity::Asking {
                kind: QuestionKind::YesNoAlways,
                ..
            }
        ));
    }

    #[test]
    fn the_pane_puts_the_fix_in_its_input() {
        let input = |line| {
            let route = route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new());
            fixed_input(&route).map(|draft| draft.as_str().to_string())
        };
        assert_eq!(input("/threads ls"), Some("/thread ls".to_string()));
        assert_eq!(input("/thread ls"), None);
    }

    #[test]
    fn resetting_input_replaces_the_draft() {
        let mut input =
            super::super::input::Input::new(ralph_core::chat_edit_mode::EditMode::Emacs);
        input.reset("/thread ls");
        assert_eq!(input.text(), "/thread ls");
    }
}
