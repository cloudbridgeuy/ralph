use super::{Activity, Attention, LogEntry, PaneLog, Toast, ToastLine, Toasts};
use crate::chat_pair::{pending_hint, QuestionKind};
use crate::chat_status::Status;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub columns: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneKey {
    DismissToast,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pane {
    pub activity: Activity,
    pub status: Option<Status>,
    pub toasts: Toasts,
    pub log: PaneLog<LogEntry>,
    pub hint: Option<String>,
    pub size: Size,
}

impl Pane {
    pub fn new(size: Size) -> Self {
        Self {
            activity: Activity::Idle,
            status: None,
            toasts: Toasts::default(),
            log: PaneLog::default(),
            hint: None,
            size,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Status(Box<Status>),
    Inbox {
        report: String,
        attention: Attention,
    },
    Notice(String),
    Changed(ToastLine),
    TurnStarted,
    TurnEnded,
    Asked(QuestionKind),
    Answered,
    HoldStarted,
    HoldEnded,
    Resized(Size),
    Key(PaneKey),
    Tick,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Draw,
    Alert,
}

pub fn step(mut pane: Pane, event: Event, now: Instant) -> (Pane, Vec<Effect>) {
    let effects = match event {
        Event::Status(status) => {
            if status.unread == 0 {
                pane.toasts.clear_sticky();
            }
            pane.status = Some(*status);
            vec![Effect::Draw]
        }
        Event::Inbox { report, attention } => post(&mut pane, report, attention, now),
        Event::Notice(text) => post(&mut pane, text, Attention::Passing, now),
        Event::Changed(line) => {
            pane.log.push(LogEntry::Toast(line.clone()));
            show(&mut pane, line, Attention::Passing, now)
        }
        Event::Key(PaneKey::DismissToast) => draw_if(pane.toasts.dismiss_newest()),
        Event::Tick => draw_if(pane.toasts.expire(now)),
        Event::TurnStarted => {
            pane.activity = pane.activity.turn_started();
            vec![Effect::Draw]
        }
        Event::TurnEnded => {
            pane.activity = pane.activity.turn_ended();
            vec![Effect::Draw]
        }
        Event::Asked(kind) => {
            pane.activity = pane.activity.asked(kind);
            if matches!(pane.activity, Activity::Asking { .. }) {
                pane.hint = Some(pending_hint(kind).to_string());
            }
            vec![Effect::Draw]
        }
        Event::Answered => {
            if matches!(pane.activity, Activity::Asking { .. }) {
                pane.hint = None;
            }
            pane.activity = pane.activity.answered();
            vec![Effect::Draw]
        }
        Event::HoldStarted => {
            pane.activity = pane.activity.hold_started();
            vec![Effect::Draw]
        }
        Event::HoldEnded => {
            pane.activity = pane.activity.hold_ended();
            vec![Effect::Draw]
        }
        Event::Resized(size) => {
            pane.size = size;
            vec![Effect::Draw]
        }
    };
    (pane, effects)
}

fn draw_if(changed: bool) -> Vec<Effect> {
    if changed {
        vec![Effect::Draw]
    } else {
        Vec::new()
    }
}

fn post(pane: &mut Pane, text: String, attention: Attention, now: Instant) -> Vec<Effect> {
    let Some(line) = ToastLine::first_line(&text) else {
        return Vec::new();
    };
    pane.log.push(LogEntry::Notice(text));
    show(pane, line, attention, now)
}

fn show(pane: &mut Pane, line: ToastLine, attention: Attention, now: Instant) -> Vec<Effect> {
    pane.toasts.push(Toast {
        line,
        attention,
        shown_at: now,
    });
    let mut effects = vec![Effect::Draw];
    if attention == Attention::Sticky {
        effects.push(Effect::Alert);
    }
    effects
}
