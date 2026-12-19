use crate::chat_mute::MuteMarker;
use crate::chat_status::Status;
use crate::status_mode::{mode, Mode};
use crate::status_queue::queue_variants;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

mod build;
#[cfg(test)]
mod fixtures;
mod layout;

pub use build::{model_variants, segments};
pub use layout::{bar, compose, layout, lines, Lines, Widths};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mode(Mode),
    Queue(Mode),
    Hold(Mode),
    Mail(Mode),
    Name,
    Thread,
    Model,
    Workers,
    Watches,
    Schedule,
    Stage,
    Process(Mode),
    Cost(Mode),
    Mute,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shade {
    ModeIdleFg,
    ModeIdleBg,
    ModeHoldFg,
    ModeHoldBg,
    ModeNapFg,
    ModeNapBg,
    ModeInboxFg,
    ModeInboxBg,
    ModeWorkFg,
    ModeWorkBg,
    StoreFg,
    WorkersFg,
    WatchesFg,
    BaseBg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Separator {
    Block,
    Powerline,
    Bar,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub fg: Shade,
    pub bg: Shade,
    pub bold: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub variants: Vec<String>,
    pub priority: u8,
    pub side: Side,
    pub kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    pub segment: usize,
    pub variant: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Context {
    pub name: String,
    pub thread: Option<String>,
    pub alias: Option<String>,
    pub resolved: Option<String>,
    pub mute: Option<MuteMarker>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Edge {
    Fill,
    Seg(Kind),
}

fn mode_bg(mode: Mode) -> Shade {
    match mode {
        Mode::Idle => Shade::ModeIdleBg,
        Mode::Hold => Shade::ModeHoldBg,
        Mode::Nap => Shade::ModeNapBg,
        Mode::Inbox => Shade::ModeInboxBg,
        Mode::Work => Shade::ModeWorkBg,
    }
}

fn mode_fg(mode: Mode) -> Shade {
    match mode {
        Mode::Idle => Shade::ModeIdleFg,
        Mode::Hold => Shade::ModeHoldFg,
        Mode::Nap => Shade::ModeNapFg,
        Mode::Inbox => Shade::ModeInboxFg,
        Mode::Work => Shade::ModeWorkFg,
    }
}

impl Kind {
    pub(super) fn bg(self) -> Shade {
        match self {
            Kind::Mode(mode)
            | Kind::Queue(mode)
            | Kind::Hold(mode)
            | Kind::Mail(mode)
            | Kind::Process(mode)
            | Kind::Cost(mode) => mode_bg(mode),
            Kind::Name
            | Kind::Thread
            | Kind::Model
            | Kind::Workers
            | Kind::Watches
            | Kind::Schedule
            | Kind::Stage
            | Kind::Mute => Shade::BaseBg,
        }
    }

    pub(super) fn fg(self) -> Shade {
        match self {
            Kind::Mode(mode)
            | Kind::Queue(mode)
            | Kind::Hold(mode)
            | Kind::Mail(mode)
            | Kind::Process(mode)
            | Kind::Cost(mode) => mode_fg(mode),
            Kind::Name | Kind::Thread | Kind::Model => Shade::StoreFg,
            Kind::Workers | Kind::Mute => Shade::WorkersFg,
            Kind::Watches | Kind::Schedule | Kind::Stage => Shade::WatchesFg,
        }
    }

    pub(super) fn bold(self) -> bool {
        matches!(self, Kind::Mode(_) | Kind::Cost(_))
    }
}

impl Edge {
    pub(super) fn bg(self) -> Shade {
        match self {
            Edge::Fill => Shade::BaseBg,
            Edge::Seg(kind) => kind.bg(),
        }
    }
}

impl Segment {
    pub(super) fn new(side: Side, kind: Kind, priority: u8, variants: Vec<String>) -> Self {
        Self {
            variants,
            priority,
            side,
            kind,
        }
    }
}
