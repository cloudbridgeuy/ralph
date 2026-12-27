use crate::chat::editor::ChatCompleter;
use crate::chat::queue::{Queue, Queued};
use ralph_core::cancel::CancelToken;
use ralph_core::chat_edit_mode::EditMode;
use ralph_core::chat_pair::{PairId, QuestionKind};
use ralph_core::chat_pane::{BusyText, Event, HoldWait};
use ralph_core::chat_runs::Lands;
use ralph_core::chat_status::Route;
use ralph_core::chat_surf::Trail;
use ralph_core::chat_thread::ThreadRef;
use ralph_core::program_status::MarkdownLinks;
use ralph_core::serve_remote::RemotePath;
use ralph_server::chat::serve_proto::{Bar, ClientMsg, SteerRefused, SteerTo};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender};
use std::sync::Arc;
use std::thread::JoinHandle;

use super::status::StatusLine;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::chat) struct QuestionId(pub(in crate::chat) u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::chat) struct QuestionText(String);

impl QuestionText {
    pub(in crate::chat) fn new(text: &str) -> Self {
        Self(
            crate::frame::strip_ansi(text)
                .chars()
                .map(|ch| {
                    if ch.is_control() && ch != '\n' {
                        '\u{fffd}'
                    } else {
                        ch
                    }
                })
                .collect(),
        )
    }

    pub(in crate::chat) fn as_str(&self) -> &str {
        &self.0
    }
}

pub(in crate::chat) enum Inbound {
    Event(Event),
    HoldStarted(CancelToken, HoldWait),
    Draft(String),
    Return(Queued),
    History(Vec<String>),
    Thread(Trail),
    Ask {
        id: QuestionId,
        text: QuestionText,
        kind: QuestionKind,
        hinted: bool,
    },
    Withdraw(QuestionId),
    Turn {
        cancel: CancelToken,
        queue: Queue,
        on: Option<ThreadRef>,
    },
    TurnEnded(SyncSender<Handback>),
    Watching(bool),
    Busy(Option<BusyText>),
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(in crate::chat) enum Steered {
    #[default]
    Untouched,
    Tried(Trail),
}

#[derive(Default)]
pub(in crate::chat) struct Handback {
    pub(in crate::chat) queue: Queue,
    pub(in crate::chat) steered: Steered,
}

#[derive(Debug, thiserror::Error)]
pub(in crate::chat) enum SteerFailed {
    #[error("steer refused: {0}")]
    Refused(SteerRefused),
    #[error("steer got no answer from ralph serve")]
    Lost,
}

#[derive(Debug)]
pub(in crate::chat) enum Outbound {
    Line(Queued),
    Answer {
        id: QuestionId,
        answer: Option<String>,
    },
    Quit,
}

pub(in crate::chat) trait Side: Send {
    fn settle(&self, route: &Route, line: &str, thread: Option<ThreadRef>) -> bool;
    fn send(&self, msg: ClientMsg, landing: Lands);
    fn reprint(&self, thread: Option<ThreadRef>) -> String;
    fn upload(&self, thread: Option<ThreadRef>, bytes: &[u8]) -> Result<RemotePath, String>;
    fn steer(&self, pair: &PairId, to: SteerTo) -> Result<(), SteerFailed>;
}

pub(in crate::chat) struct Setup {
    pub(in crate::chat) side: Box<dyn Side>,
    pub(in crate::chat) status: StatusLine,
    pub(in crate::chat) pair: PairId,
    pub(in crate::chat) target: String,
    pub(in crate::chat) facts: Box<dyn Fn() -> Option<Bar> + Send>,
    pub(in crate::chat) rows: Receiver<String>,
    pub(in crate::chat) editor: Vec<String>,
    pub(in crate::chat) mode: EditMode,
    pub(in crate::chat) links: MarkdownLinks,
    pub(in crate::chat) history: Vec<String>,
    pub(in crate::chat) trail: Trail,
    pub(in crate::chat) completer: Box<dyn Fn(Option<ThreadRef>) -> ChatCompleter + Send>,
}

pub(in crate::chat) struct Panel {
    pub(in crate::chat) to: Sender<Inbound>,
    pub(in crate::chat) from: Receiver<Outbound>,
    pub(in crate::chat) next_question: Cell<u64>,
    pub(in crate::chat) hold: RefCell<Option<(u64, HoldWait)>>,
    pub(in crate::chat) quit: Cell<bool>,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) shell: Option<JoinHandle<VecDeque<Queued>>>,
    pub(super) failed: RefCell<VecDeque<Queued>>,
    pub(super) return_gate: Arc<std::sync::Mutex<()>>,
}

impl Panel {
    pub(in crate::chat) fn show_busy(&self, text: BusyText) -> BusySign<'_> {
        let _ = self.to.send(Inbound::Busy(Some(text)));
        BusySign(self)
    }

    pub(in crate::chat) fn return_line(&self, line: Queued) -> bool {
        let _guard = self
            .return_gate
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        match self.to.send(Inbound::Return(line)) {
            Ok(()) => true,
            Err(std::sync::mpsc::SendError(Inbound::Return(line))) => {
                self.failed.borrow_mut().push_back(line);
                self.quit.set(true);
                false
            }
            Err(_) => unreachable!(),
        }
    }

    pub(in crate::chat) fn finish(&mut self) -> VecDeque<Queued> {
        self.stop.store(true, Ordering::SeqCst);
        let mut lines = VecDeque::new();
        if let Some(shell) = self.shell.take() {
            if let Ok(waiting) = shell.join() {
                lines = waiting;
            }
        }
        lines.append(self.failed.get_mut());
        lines.extend(self.from.try_iter().filter_map(|message| match message {
            Outbound::Line(line) => Some(line),
            _ => None,
        }));
        lines
    }
}

pub(in crate::chat) struct BusySign<'a>(&'a Panel);

impl Drop for BusySign<'_> {
    fn drop(&mut self) {
        let _ = self.0.to.send(Inbound::Busy(None));
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(shell) = self.shell.take() {
            let _ = shell.join();
        }
    }
}

#[cfg(test)]
impl Panel {
    pub(in crate::chat) fn for_test(to: Sender<Inbound>, from: Receiver<Outbound>) -> Self {
        Self {
            to,
            from,
            stop: Arc::new(AtomicBool::new(false)),
            shell: None,
            failed: Default::default(),
            return_gate: Default::default(),
            next_question: std::cell::Cell::new(0),
            hold: Default::default(),
            quit: std::cell::Cell::new(false),
        }
    }
}
