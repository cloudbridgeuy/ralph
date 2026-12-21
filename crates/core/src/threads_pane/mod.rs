mod machine;
mod needs;
mod rows;

#[cfg(test)]
mod rows_tests;
#[cfg(test)]
mod tests;

use crate::chat_pane::Size;
use crate::chat_status::Status;
use crate::chat_thread_id::{RowState as ThreadRowState, ThreadId, ThreadLabel, ThreadRow};
use crate::chat_thread_table::ThreadLive;
use crate::status_mode::Mode;
use crate::worker::{BlockedContent, Report, ReportKind, WorkerId};
use crate::workers_view::RowState;
use chrono::NaiveTime;

pub use machine::{status_with_report, step};
pub use rows::{view, BoardView};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BoardPlace {
    Main,
    Thread(ThreadId),
}

impl BoardPlace {
    pub fn thread_id(&self) -> Option<&ThreadId> {
        match self {
            Self::Main => None,
            Self::Thread(id) => Some(id),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Main => "main",
            Self::Thread(id) => id.as_str(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Fold {
    #[default]
    Folded,
    Expanded,
}

impl Fold {
    pub fn toggle(self) -> Self {
        match self {
            Self::Folded => Self::Expanded,
            Self::Expanded => Self::Folded,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TurnActivity {
    #[default]
    Idle,
    Running,
    Holding,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardLink {
    Live {
        at: NaiveTime,
    },
    Down {
        last_seen: Option<NaiveTime>,
        attempt: u32,
    },
    Lost {
        last_seen: Option<NaiveTime>,
        reason: String,
    },
}

impl BoardLink {
    pub fn last_seen(&self) -> Option<NaiveTime> {
        match self {
            Self::Live { at } => Some(*at),
            Self::Down { last_seen, .. } | Self::Lost { last_seen, .. } => *last_seen,
        }
    }

    pub fn is_live(&self) -> bool {
        matches!(self, Self::Live { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Need {
    Permission {
        place: BoardPlace,
        worker: WorkerId,
        tool: String,
        summary: String,
    },
    ChatAsk {
        place: BoardPlace,
        tool: String,
        summary: String,
    },
    Report {
        place: BoardPlace,
        worker: WorkerId,
        kind: ReportKind,
        headline: String,
    },
    Unread {
        place: BoardPlace,
        count: usize,
    },
}

impl Need {
    pub fn place(&self) -> &BoardPlace {
        match self {
            Self::Permission { place, .. }
            | Self::ChatAsk { place, .. }
            | Self::Report { place, .. }
            | Self::Unread { place, .. } => place,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockNeed {
    pub place: BoardPlace,
    pub worker: WorkerId,
    pub content: BlockedContent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskNeed {
    pub place: BoardPlace,
    pub content: BlockedContent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerLine {
    pub id: WorkerId,
    pub state: RowState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadLine {
    pub place: BoardPlace,
    pub label: Option<ThreadLabel>,
    pub state: ThreadRowState,
    pub live: ThreadLive,
    pub activity: TurnActivity,
    pub mode: Option<Mode>,
    pub unread: usize,
    pub workers: Vec<WorkerLine>,
    pub fold: Fold,
}

impl ThreadLine {
    pub(crate) fn main() -> Self {
        Self {
            place: BoardPlace::Main,
            label: None,
            state: ThreadRowState::Open,
            live: ThreadLive::Idle,
            activity: TurnActivity::Idle,
            mode: None,
            unread: 0,
            workers: Vec::new(),
            fold: Fold::Folded,
        }
    }

    pub(crate) fn from_row(row: ThreadRow) -> Self {
        Self {
            place: BoardPlace::Thread(row.id),
            label: Some(row.label),
            state: row.state,
            live: ThreadLive::Idle,
            activity: TurnActivity::Idle,
            mode: None,
            unread: 0,
            workers: Vec::new(),
            fold: Fold::Folded,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Board {
    pub store_name: Option<String>,
    pub threads: Vec<ThreadLine>,
    pub needs: Vec<Need>,
    pub cursor: usize,
    pub link: BoardLink,
    pub size: Size,
}

impl Board {
    pub fn connecting(size: Size) -> Self {
        Self {
            store_name: None,
            threads: vec![ThreadLine::main()],
            needs: Vec::new(),
            cursor: 0,
            link: BoardLink::Down {
                last_seen: None,
                attempt: 1,
            },
            size,
        }
    }

    pub fn is_open_place(&self, place: &BoardPlace) -> bool {
        self.threads
            .iter()
            .any(|thread| &thread.place == place && thread.state == ThreadRowState::Open)
    }

    pub fn open_threads(&self) -> Vec<ThreadId> {
        self.threads
            .iter()
            .filter(|thread| thread.state == ThreadRowState::Open)
            .filter_map(|thread| thread.place.thread_id().cloned())
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardKey {
    Up,
    Down,
    ToggleWorkers,
    ExpandWorkers,
    FoldWorkers,
    Quit,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    StoreName(String),
    Threads(Vec<ThreadRow>),
    Live {
        open: Vec<ThreadId>,
        busy: Vec<ThreadId>,
        attached: Vec<ThreadId>,
    },
    Status {
        place: BoardPlace,
        status: Box<Status>,
        activity: TurnActivity,
    },
    Standing {
        blocked: Vec<BlockNeed>,
        asks: Vec<AskNeed>,
    },
    Inbox {
        place: BoardPlace,
        report: Report,
        unread: usize,
    },
    Blocked {
        place: BoardPlace,
        worker: WorkerId,
        content: Option<BlockedContent>,
    },
    Key(BoardKey),
    Resized(Size),
    WireLost {
        attempt: u32,
    },
    Redialed {
        at: NaiveTime,
    },
    ServeChanged,
    GaveUp(String),
    Clock(NaiveTime),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Draw,
    PollNow,
    Quit,
}
