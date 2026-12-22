use super::commands::{CommandOut, CommandSink, Typed};
use super::complete::complete;
use super::draw::{draft_area, draw, lines_area, Chrome};
use super::editor;
use super::history;
use super::keys::{route, KeyRoute};
use super::link::{Handback, Inbound, Outbound, Panel, Setup, Side, Steered};
use super::paste::paste;
use super::status::{Boxed, Running};
use super::term::Screen;
use crate::chat::queue::{on_exit, queued_marker, Action, EditorExit, Queue};
use crate::clipboard::read_image_bytes;
use crossterm::event::{self, Event as Input, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ralph_core::cancel::CancelToken;
use ralph_core::chat_draft::{editor_prefill, Draft};
use ralph_core::chat_edit_mode::{esc_twice, PromptMode};
use ralph_core::chat_pair::{attached_outputs, info_text, output_toast, PairInfo, QuestionKind};
use ralph_core::chat_pane::{
    mid_turn, step, Activity, Effect, Event, MidTurn, Pane, Recall, Resume, Size, ToastLine,
};
use ralph_core::chat_runs::Lands;
use ralph_core::chat_status::{prompt_footer, route_input, EmptySubmit, Route, Status};
use ralph_core::chat_thread::ThreadRef;
use ralph_server::chat::serve_proto::{ClientMsg, SendTarget, SteerTo};
use ratatui_textarea::TextArea;
use std::collections::{BTreeSet, VecDeque};
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::thread::{self};
use std::time::{Duration, Instant};

fn asks_info(line: &str) -> bool {
    route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new()) == Route::Info
}

fn fixed_input(route: &Route) -> Option<TextArea<'static>> {
    let Route::Mistyped(typo) = route else {
        return None;
    };
    Draft::parse(&typo.draft()).map(|draft| draft_area(&draft))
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
    input: TextArea<'static>,
    recall: Recall,
    history: Vec<String>,
    screen: Screen,
    setup: Setup,
    boxed: Boxed,
    cancel: Option<CancelToken>,
    turn_on: Option<ThreadRef>,
    steered: bool,
    watching: bool,
    queue: Queue,
    esc_pending: bool,
    outputs: Option<usize>,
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
    let shell = Shell {
        pane: Pane::new(Size { columns, rows }),
        input: lines_area(Vec::new()),
        recall: Recall::new(setup.history.clone()),
        history: setup.history.clone(),
        screen,
        setup,
        boxed: Boxed::default(),
        cancel: None,
        turn_on: None,
        steered: false,
        watching: false,
        queue: Queue::default(),
        esc_pending: false,
        outputs: None,
        out,
        stop: Arc::clone(&stop),
    };
    let shell = Some(thread::spawn(move || shell.run(&inbound)));
    Ok(Panel {
        to,
        from,
        stop,
        shell,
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
                    Ok(Input::Key(key)) if key.kind == KeyEventKind::Press => self.key(key),
                    Ok(Input::Paste(text)) => {
                        self.input
                            .insert_str(text.replace("\r\n", "\n").replace('\r', "\n"));
                    }
                    Ok(Input::Resize(columns, rows)) => {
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
            Inbound::Draft(text) => {
                if let Some(draft) = Draft::parse(&text).filter(|_| self.draft_is_empty()) {
                    self.input = draft_area(&draft);
                }
            }
            Inbound::History(lines) => {
                self.recall = Recall::new(lines.clone());
                self.history = lines;
            }
            Inbound::Thread(thread) => {
                self.apply(vec![Event::HoldEnded]);
                self.setup.thread = thread;
            }
            Inbound::Ask { kind, hinted } => {
                self.apply(vec![Event::Asked(kind)]);
                if !hinted {
                    self.pane.hint = None;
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
                    true => Steered::Tried(self.setup.thread.clone()),
                    false => Steered::Untouched,
                };
                let queue = std::mem::take(&mut self.queue);
                let _ = reply.send(Handback { queue, steered });
            }
            Inbound::Watching(watching) => self.watching = watching,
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
        self.apply(toast.map(Event::Changed).into_iter().collect());
    }

    fn apply(&mut self, events: Vec<Event>) {
        let mut todo: VecDeque<Event> = events.into();
        while let Some(event) = todo.pop_front() {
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
                self.input = draft_area(&draft);
                Vec::new()
            }
            Effect::Suspend => self.edit(),
            Effect::Alert => {
                let _ = io::stdout().write_all(b"\x07");
                Vec::new()
            }
            Effect::Draw | Effect::Command(_) | Effect::Switch(_) => Vec::new(),
        }
    }

    fn edit(&mut self) -> Vec<Event> {
        let reply = self.setup.side.reprint(self.setup.thread.clone());
        let prefill = editor_prefill(&reply, &self.input.lines().join("\n"));
        let argv = self.setup.editor.clone();
        self.screen
            .suspend(|| editor::run(&argv, &prefill))
            .unwrap_or_else(|error| {
                vec![
                    Event::EditorClosed(None),
                    Event::Notice(format!("terminal failed: {error}")),
                ]
            })
    }

    fn paint(&mut self) {
        let columns = self.pane.size.columns;
        let running = (self.turn_runs() || self.watching).then_some(Running {
            queued: self.queue.entries.len(),
        });
        let bar = (self.setup.facts)();
        let facts = bar.clone().map(Status::from).unwrap_or_default();
        let footer = prompt_footer(
            self.pane.hint.as_deref(),
            &facts,
            usize::from(columns),
            PromptMode::Emacs,
        );
        let status = self.setup.status.line(bar.as_ref(), running, columns);
        let chrome = Chrome {
            status: &status,
            footer: &footer,
            colors: &self.setup.status.colors,
            leading: self.setup.status.leading,
        };
        let _ = self
            .screen
            .draw(|frame| draw(frame, &self.pane, &chrome, &self.input));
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

    fn draft_is_empty(&self) -> bool {
        self.input.lines().iter().all(String::is_empty)
    }

    fn target(&self) -> SendTarget {
        self.setup
            .thread
            .clone()
            .map_or(SendTarget::Main, SendTarget::Thread)
    }

    fn key(&mut self, key: KeyEvent) {
        let esc = self.setup.esc_clears && key.code == KeyCode::Esc;
        let (pending, twice) = esc_twice(self.esc_pending, esc);
        self.esc_pending = pending;
        match route(key, self.draft_is_empty(), twice) {
            KeyRoute::Pane(pane_key) => self.apply(vec![Event::Key(pane_key)]),
            KeyRoute::OpenEditor => self.apply(vec![Event::OpenEditor]),
            KeyRoute::PasteImage => self.paste_image(),
            KeyRoute::HistoryUp => {
                history::up(&mut self.recall, &mut self.input);
            }
            KeyRoute::HistoryDown => {
                history::down(&mut self.recall, &mut self.input);
            }
            KeyRoute::Complete => {
                let completer = (self.setup.completer)(self.setup.thread.clone());
                let event = complete(&mut self.input, &completer);
                self.apply(event.into_iter().collect());
            }
            KeyRoute::ClearDraft => self.input = lines_area(Vec::new()),
            KeyRoute::Newline => self.input.insert_newline(),
            KeyRoute::Textarea => self.typed(key),
        }
    }

    fn typed(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let breaks = key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Char('c') if ctrl => self.interrupt(),
            KeyCode::Char('d') if ctrl && self.draft_is_empty() => {
                if matches!(self.pane.activity, Activity::Idle | Activity::Holding) {
                    let _ = self.out.send(Outbound::Quit);
                }
            }
            KeyCode::Enter if !breaks => self.submit(),
            KeyCode::Char(key_char) if !ctrl && self.one_key() => {
                self.answer(Some(key_char.to_string()));
            }
            _ => {
                self.input.input(key);
            }
        }
    }

    fn one_key(&self) -> bool {
        self.draft_is_empty()
            && matches!(
                self.pane.activity,
                Activity::Asking {
                    kind: QuestionKind::YesNoAlways,
                    ..
                }
            )
    }

    fn interrupt(&mut self) {
        if !self.draft_is_empty() {
            self.input = lines_area(Vec::new());
            return;
        }
        match self.pane.activity {
            Activity::Asking { .. } => self.answer(None),
            Activity::TurnRunning => {
                let queue = std::mem::take(&mut self.queue);
                let (queue, action) = on_exit(queue, EditorExit::Cancelled, self.target());
                self.queue = queue;
                if let Some(cancel) = self.cancel.as_ref().filter(|_| action == Action::Cancel) {
                    cancel.cancel();
                }
            }
            Activity::Idle | Activity::Holding => {}
        }
    }

    fn answer(&mut self, answer: Option<String>) {
        let _ = self.out.send(Outbound::Answer(answer));
        self.apply(vec![Event::Answered]);
    }

    fn submit(&mut self) {
        let line = self.input.lines().join("\n");
        if line.trim().is_empty() {
            return;
        }
        self.input = lines_area(Vec::new());
        if !matches!(self.pane.activity, Activity::Asking { .. }) {
            self.history.push(line.clone());
            self.recall = Recall::new(self.history.clone());
        }
        match self.pane.activity {
            Activity::Asking { .. } => self.answer(Some(line)),
            _ if asks_info(&line) => self.apply(vec![Event::Notice(self.info())]),
            Activity::TurnRunning => self.mid_turn(&line),
            Activity::Idle | Activity::Holding => {
                let _ = self.out.send(Outbound::Line(line));
            }
        }
    }

    fn info(&self) -> String {
        let bar = (self.setup.facts)();
        let thread = self.setup.thread.as_ref().map(ToString::to_string);
        info_text(&PairInfo {
            id: &self.setup.pair,
            target: &self.setup.target,
            facts: bar.as_ref().and_then(|bar| bar.pair.as_ref()),
            thread: thread.as_deref(),
        })
    }

    fn mid_turn(&mut self, line: &str) {
        let route = route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new());
        if self
            .setup
            .side
            .settle(&route, line, self.setup.thread.clone())
        {
            if let Some(input) = fixed_input(&route) {
                self.input = input;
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
        let waiting = self.queue.entries.len();
        let queue = std::mem::take(&mut self.queue);
        let wired = Wired(self.setup.side.as_ref());
        let mut sink = CommandSink::new(wired, self.pane.size.columns, self.setup.links);
        self.queue = sink.command(&route, &typed, self.turn_on.as_ref(), queue);
        let marker = queued_marker(waiting, &self.queue);
        let toast = marker.and_then(|text| ToastLine::first_line(&text));
        self.apply(toast.map(Event::Changed).into_iter().collect());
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
                self.setup.thread = to;
                format!("steered to {named}")
            }
            Err(failed) => failed.to_string(),
        };
        let toast = ToastLine::first_line(&text);
        self.apply(toast.map(Event::Changed).into_iter().collect());
    }

    fn paste_image(&mut self) {
        let thread = self.setup.thread.clone();
        let side = &self.setup.side;
        let event = paste(&mut self.input, read_image_bytes, |bytes| {
            side.upload(thread, bytes)
        });
        self.apply(event.into_iter().collect());
    }
}

#[cfg(test)]
mod tests {
    use super::{fixed_input, route_input, EmptySubmit};
    use std::collections::BTreeSet;

    #[test]
    fn the_pane_puts_the_fix_in_its_input() {
        let input = |line| {
            let route = route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new());
            fixed_input(&route).map(|area| area.lines().to_vec())
        };
        assert_eq!(input("/threads ls"), Some(vec!["/thread ls".to_string()]));
        assert_eq!(input("/thread ls"), None);
    }
}
