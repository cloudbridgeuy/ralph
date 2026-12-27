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
use crate::chat::queue::{on_exit, Action, EditorExit, Queue, Queued};
use crate::clipboard::read_image_bytes;
use crossterm::event::{
    self, Event as TerminalEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
};
use ralph_core::cancel::CancelToken;
use ralph_core::chat_draft::{editor_prefill, Draft};
use ralph_core::chat_pair::{attached_outputs, info_text, output_toast, PairInfo};
use ralph_core::chat_pane::{
    mid_turn, pane_action, reply_choice_key, reply_step, step, Activity, BusyText, Effect, Event,
    HoldInput, HoldWait, MidTurn, Pane, PaneAction, PaneInput, PaneKey, Recall, ReplyEffect,
    ReplyEvent, ReplyFocus, ReplyPhase, Resume, Size, ToastLine,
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

#[derive(Default)]
struct Returns {
    waiting: VecDeque<Queued>,
    editing: Option<SendTarget>,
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
    busy: Option<(BusyText, Instant)>,
    queue: Queue,
    returns: Returns,
    return_gate: Arc<std::sync::Mutex<()>>,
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
    let return_gate = Arc::default();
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
        busy: None,
        queue: Queue::default(),
        returns: Returns::default(),
        return_gate: Arc::clone(&return_gate),
        outputs: None,
        question: None,
        out,
        stop: Arc::clone(&stop),
    };
    let shell = Some(thread::spawn(move || shell.run(inbound)));
    Ok(Panel {
        to,
        from,
        stop,
        shell,
        next_question: std::cell::Cell::new(0),
        hold: Default::default(),
        quit: std::cell::Cell::new(false),
        failed: Default::default(),
        return_gate,
    })
}

impl Shell {
    fn run(mut self, inbound: Receiver<Inbound>) -> VecDeque<Queued> {
        self.run_loop(&inbound);
        self.park_return();
        let _guard = self
            .return_gate
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        self.returns
            .waiting
            .extend(inbound.try_iter().filter_map(|msg| match msg {
                Inbound::Return(item) => Some(item),
                _ => None,
            }));
        drop(inbound);
        self.returns.waiting
    }

    fn run_loop(&mut self, inbound: &Receiver<Inbound>) {
        while !self.stop.load(Ordering::SeqCst) {
            loop {
                match inbound.try_recv() {
                    Ok(msg) => self.inbound(msg),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            if !self.returns.waiting.is_empty() {
                self.restore_return(self.target());
            }
            self.notices();
            self.watch_outputs();
            self.apply(vec![Event::Tick]);
            if self.paint().is_err() {
                self.reply(ReplyEvent::Disarm);
                return;
            }
            if matches!(
                self.pane.reply,
                ReplyPhase::Draining(_) | ReplyPhase::SettlingDrain
            ) {
                for _ in 0..64 {
                    match self.poll_event(Duration::ZERO) {
                        Ok(true) => {}
                        Ok(false) => {
                            self.drained();
                            break;
                        }
                        Err(_) => {
                            self.reply(ReplyEvent::Disarm);
                            return;
                        }
                    }
                }
                continue;
            }
            if self.poll_event(TICK).is_err() {
                self.reply(ReplyEvent::Disarm);
                return;
            }
        }
    }

    fn poll_event(&mut self, timeout: Duration) -> io::Result<bool> {
        if !event::poll(timeout)? {
            return Ok(false);
        }
        self.terminal_event(event::read()?);
        Ok(true)
    }

    fn terminal_event(&mut self, event: TerminalEvent) {
        let previous = if self.returns.editing.is_some()
            && matches!(&event, TerminalEvent::Key(_) | TerminalEvent::Paste(_))
        {
            self.recall
                .held()
                .map(str::to_string)
                .or_else(|| self.recall.preview().map(|_| self.input.text().to_string()))
        } else {
            None
        };
        match event {
            TerminalEvent::Key(key) if key.kind != KeyEventKind::Release => self.key(key),
            TerminalEvent::Paste(text) => self.pasted(&text),
            TerminalEvent::Resize(columns, rows) => {
                self.apply(vec![Event::Resized(Size { columns, rows })])
            }
            _ => {}
        }
        if self.returns.editing.is_some()
            && self.recall.held().is_none()
            && self.recall.preview().is_none()
        {
            if let Some(line) = previous.filter(|line| line != self.input.text()) {
                if let Some(target) = self.returns.editing.take() {
                    if !line.is_empty() {
                        self.returns.waiting.push_front(Queued { target, line });
                    }
                }
            } else if self.input.text().is_empty() {
                self.returns.editing = None;
            }
        }
    }

    fn inbound(&mut self, msg: Inbound) {
        match msg {
            Inbound::Return(item) => self.returns.waiting.push_back(item),
            Inbound::Event(event) => self.apply(vec![event]),
            Inbound::HoldStarted(cancel, wait) => {
                if matches!(self.pane.activity, Activity::Idle) {
                    self.cancel = Some(cancel);
                    self.apply(vec![Event::HoldStarted(wait)]);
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
                self.show_question();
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
            Inbound::Busy(text) => self.busy = text.map(|text| (text, Instant::now())),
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
            if matches!(event, Event::Resized(_)) {
                self.reply(ReplyEvent::Disarm);
            }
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
            Effect::Suspend => {
                self.reply(ReplyEvent::Disarm);
                self.edit()
            }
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

    fn paint(&mut self) -> io::Result<()> {
        if matches!(self.pane.reply, ReplyPhase::Drawing(_)) {
            self.show_question();
        }
        let columns = self.pane.size.columns;
        let bar = (self.setup.facts)();
        let (running, mut footer) = match &self.busy {
            Some((text, started)) => (
                Some(Running::Busy {
                    seconds: started.elapsed().as_secs(),
                }),
                priority_footer(text.as_str(), usize::from(columns), self.input.mode()),
            ),
            None => {
                let running = match self.pane.held_workers.as_ref().map(|held| &held.wait) {
                    Some(HoldWait::Report { since, .. }) => Some(Running::Hold {
                        seconds: since.elapsed().as_secs(),
                    }),
                    Some(HoldWait::Tour { .. }) | None => (self.turn_runs() || self.watching)
                        .then_some(Running::Turn {
                            queued: self.queue.entries.len(),
                        }),
                };
                let facts = bar.clone().map(Status::from).unwrap_or_default();
                (
                    running,
                    self.pane.footer(
                        &facts,
                        self.input.mode(),
                        if self.recall.preview().is_some() {
                            HoldInput::Search
                        } else if !self.draft_is_empty() {
                            HoldInput::Draft
                        } else {
                            HoldInput::Empty
                        },
                    ),
                )
            }
        };
        if let Activity::Asking { kind, .. } = self.pane.activity {
            let choices = if kind == ralph_core::chat_pair::QuestionKind::YesNoAlways {
                "y/n/a"
            } else {
                "y/n"
            };
            footer = match self.pane.reply {
                ReplyPhase::Ready(ReplyFocus::Prompt) if self.draft_is_empty() => {
                    format!("{choices} + Enter · ?")
                }
                ReplyPhase::Ready(ReplyFocus::Prompt) => "F2 review · ?".into(),
                ReplyPhase::Ready(ReplyFocus::Review) => format!("review: {choices} + Enter"),
                ReplyPhase::Selected(focus, choice) => format!(
                    "{}{} + Enter",
                    if focus == ReplyFocus::Review {
                        "review: "
                    } else {
                        ""
                    },
                    reply_choice_key(choice)
                ),
                _ => "Question".into(),
            };
        }
        if self.busy.is_none()
            && matches!(self.pane.activity, Activity::Idle)
            && self.returns.editing.is_some()
        {
            footer = "unsent · Enter sends".into();
        }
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
        let mut visible = false;
        self.screen.draw(|frame| {
            let area = frame.area();
            let height = area
                .height
                .saturating_sub(2 + super::draw::held_rows(&self.pane).len() as u16);
            visible = area.width > 0
                && height > 0
                && self.pane.kept.is_open()
                && self.question.is_some()
                && self
                    .pane
                    .kept
                    .rows(area.width, height)
                    .last()
                    .is_some_and(|row| !row.trim().is_empty());
            draw(frame, &self.pane, &chrome, view)
        })?;
        self.painted(visible);
        Ok(())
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
        self.park_return();
        let text = self
            .recall
            .held()
            .unwrap_or_else(|| self.input.text())
            .to_string();
        self.recall.switch_thread();
        self.input.reset(&text);
    }

    fn restore_return(&mut self, target: SendTarget) {
        if !self.input.text().is_empty()
            || !matches!(self.pane.activity, Activity::Idle)
            || self.awaiting_thread
            || self.pane.kept.is_open()
            || self.recall.preview().is_some()
            || self.recall.held().is_some()
            || self.returns.editing.is_some()
        {
            return;
        }
        if let Some(index) = self
            .returns
            .waiting
            .iter()
            .position(|item| item.target == target)
        {
            let Some(item) = self.returns.waiting.remove(index) else {
                return;
            };
            self.input.reset(&item.line);
            self.returns.editing = Some(item.target);
            self.pane.reply = ReplyPhase::SettlingDraw;
        }
    }

    fn park_return(&mut self) {
        if let Some(target) = self.returns.editing.take() {
            let line = self
                .recall
                .held()
                .unwrap_or_else(|| self.input.text())
                .to_string();
            if !line.is_empty() {
                self.returns.waiting.push_front(Queued { target, line });
            }
            self.input.reset("");
            self.recall.end_walk();
        }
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

    fn reply(&mut self, event: ReplyEvent) -> ReplyEffect {
        let kind = match self.pane.activity {
            Activity::Asking { kind, .. } => kind,
            _ => ralph_core::chat_pair::QuestionKind::YesNo,
        };
        let (phase, effect) = reply_step(self.pane.reply, kind, self.draft_is_empty(), event);
        self.pane.reply = phase;
        match effect {
            ReplyEffect::Flush(ch) | ReplyEffect::FlushThenEdit(ch) => {
                self.input.insert(&ch.to_string())
            }
            ReplyEffect::Redraw => self.show_question(),
            ReplyEffect::Answer(choice) => self.answer(Some(reply_choice_key(choice).to_string())),
            _ => {}
        }
        effect
    }

    fn show_question(&mut self) {
        if let Some((_, text)) = &self.question {
            let extra = self
                .pane
                .kept
                .iter()
                .next_back()
                .is_none_or(|last| last.trim_end() != text.as_str().trim_end())
                .then(|| text.as_str().to_string());
            self.pane.kept.open(extra);
        }
    }

    fn painted(&mut self, visible: bool) {
        if visible || matches!(self.pane.reply, ReplyPhase::SettlingDraw) {
            self.reply(ReplyEvent::Drawn);
        }
    }

    fn drained(&mut self) {
        self.reply(ReplyEvent::Drained);
    }

    fn pasted(&mut self, text: &str) {
        if !matches!(self.pane.activity, Activity::Asking { .. })
            || matches!(
                self.reply(ReplyEvent::Paste),
                ReplyEffect::Edit | ReplyEffect::FlushThenEdit(_)
            )
        {
            self.pane.kept.close();
            paste_text(&mut self.input, &mut self.recall, text);
        }
    }

    fn key(&mut self, key: KeyEvent) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        if key.kind == KeyEventKind::Repeat
            && !matches!(self.pane.activity, Activity::Asking { .. })
        {
            return;
        }
        if matches!(self.pane.activity, Activity::Asking { .. }) {
            if key.kind != KeyEventKind::Press {
                self.reply(ReplyEvent::Other);
                return;
            }
            if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
                self.reply(ReplyEvent::Cancel);
                self.action(PaneInput::Interrupt);
                return;
            }
            if key.code == KeyCode::Char('?')
                && (key.modifiers == KeyModifiers::NONE || key.modifiers == KeyModifiers::SHIFT)
            {
                self.reply(ReplyEvent::Cancel);
                self.show_question();
                return;
            }
            if key.code == KeyCode::Esc
                || (key.code == KeyCode::Char('t') && key.modifiers.contains(KeyModifiers::CONTROL))
            {
                self.reply(ReplyEvent::Cancel);
                read_key(&mut self.pane, &mut self.recall, key);
                return;
            }
            let event = match (key.code, key.modifiers) {
                (KeyCode::F(2), KeyModifiers::NONE) => ReplyEvent::Review,
                (KeyCode::Enter, KeyModifiers::NONE) => ReplyEvent::Enter,
                (KeyCode::Char(ch), KeyModifiers::NONE) => ReplyEvent::Text(ch),
                (KeyCode::Char(_), KeyModifiers::SHIFT)
                    if matches!(
                        self.pane.reply,
                        ReplyPhase::Ready(ReplyFocus::Review)
                            | ReplyPhase::Selected(ReplyFocus::Review, _)
                    ) =>
                {
                    ReplyEvent::Other
                }
                (KeyCode::Char(_), KeyModifiers::SHIFT) => ReplyEvent::Paste,
                _ => ReplyEvent::Other,
            };
            let prompt = matches!(
                self.pane.reply,
                ReplyPhase::Drawing(ReplyFocus::Prompt)
                    | ReplyPhase::Draining(ReplyFocus::Prompt)
                    | ReplyPhase::Ready(ReplyFocus::Prompt)
                    | ReplyPhase::Selected(ReplyFocus::Prompt, _)
            );
            let effect = self.reply(event);
            if !matches!(effect, ReplyEffect::Edit | ReplyEffect::FlushThenEdit(_)) {
                if matches!(
                    key.code,
                    KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown
                ) && self.pane.kept.is_open()
                {
                    read_key(&mut self.pane, &mut self.recall, key);
                    return;
                }
                if !prompt || event != ReplyEvent::Other {
                    return;
                }
            }
            self.pane.kept.close();
        }
        if read_key(&mut self.pane, &mut self.recall, key) {
            return;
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
        if key == PaneInput::Submit
            && matches!(
                self.pane.reply,
                ReplyPhase::SettlingDraw | ReplyPhase::SettlingDrain
            )
        {
            return;
        }
        match pane_action(key, self.pane.activity, self.draft_is_empty()) {
            PaneAction::Clear => {
                self.returns.editing = None;
                self.input.reset("");
                self.recall.end_walk();
                self.pane.kept.close();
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
            action @ (PaneAction::MidTurn | PaneAction::Send) => {
                self.submit(action);
            }
            PaneAction::Ignore => {}
        }
    }

    fn answer(&mut self, answer: Option<String>) {
        let Some((id, _)) = self.question.as_ref() else {
            return;
        };
        let id = *id;
        let _ = self.out.send(Outbound::Answer { id, answer });
        self.question = None;
        self.pane.kept.close();
        self.apply(vec![Event::Answered]);
    }

    fn submit(&mut self, action: PaneAction) {
        if self.input.text().trim().is_empty() {
            return;
        }
        if let (Some(target), Some(line)) = (self.returns.editing.as_ref(), self.recall.held()) {
            self.returns.waiting.push_front(Queued {
                target: target.clone(),
                line: line.to_string(),
            });
            self.returns.editing = None;
            self.recall.end_walk();
        }
        let info = asks_info(self.input.text());
        if action == PaneAction::Send && !info {
            let target = self
                .returns
                .editing
                .clone()
                .unwrap_or_else(|| self.target());
            self.send_line(target);
            return;
        }
        let line = self.input.text().to_string();
        self.input.reset("");
        self.recall.record(&line);
        self.returns.editing = None;
        if info {
            let info = self.info();
            self.pane.kept.open(Some(info));
        } else if action == PaneAction::MidTurn {
            self.mid_turn(&line);
        }
    }

    fn send_line(&mut self, target: SendTarget) {
        let item = Queued {
            target,
            line: self.input.text().to_string(),
        };
        match self.out.send(Outbound::Line(item)) {
            Ok(()) => {
                self.recall.record(self.input.text());
                self.input.reset("");
                self.returns.editing = None;
            }
            Err(error) => {
                if let Outbound::Line(item) = error.0 {
                    self.returns.editing = Some(item.target);
                }
            }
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
mod tests;
