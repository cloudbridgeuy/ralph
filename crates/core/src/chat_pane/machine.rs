use super::{Activity, Attention, Link, LogEntry, PaneLog, Surface, Toast, ToastLine, Toasts};
use crate::chat_draft::Draft;
use crate::chat_pair::{pending_hint, QuestionKind};
use crate::chat_status::{Route, Status};
use crate::chat_switch::SwitchRequest;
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
    pub surface: Surface,
    pub link: Link,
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
            surface: Surface::Drawn,
            link: Link::Live,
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
    OpenEditor,
    EditorClosed(Option<Draft>),
    WireLost,
    Redialed,
    GaveUp(String),
    Tick,
    Command(Box<Route>),
    Switch(SwitchRequest),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Draw,
    SetDraft(Draft),
    Suspend,
    Alert,
    Command(Box<Route>),
    Switch(SwitchRequest),
}

pub fn step(mut pane: Pane, event: Event, now: Instant) -> (Pane, Vec<Effect>) {
    let mut effects = match event {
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
        Event::OpenEditor if pane.surface == Surface::Drawn => {
            pane.surface = Surface::EditorOpen;
            vec![Effect::Suspend]
        }
        Event::EditorClosed(draft) if pane.surface == Surface::EditorOpen => {
            pane.surface = Surface::Drawn;
            let mut effects: Vec<Effect> = draft.map(Effect::SetDraft).into_iter().collect();
            effects.push(Effect::Draw);
            effects
        }
        Event::OpenEditor | Event::EditorClosed(_) => Vec::new(),
        Event::WireLost => {
            pane.link = pane.link.wire_lost();
            vec![Effect::Draw]
        }
        Event::Redialed => {
            pane.link = pane.link.redialed();
            vec![Effect::Draw]
        }
        Event::GaveUp(reason) if matches!(pane.link, Link::Redialing { .. }) => {
            pane.link = pane.link.gave_up();
            post(
                &mut pane,
                format!("gave up reconnecting: {reason}"),
                Attention::Sticky,
                now,
            )
        }
        Event::GaveUp(_) => Vec::new(),
        Event::Command(route) => vec![Effect::Command(route)],
        Event::Switch(request) => vec![Effect::Switch(request)],
    };
    if pane.surface == Surface::EditorOpen {
        effects.retain(|effect| !matches!(effect, Effect::Draw));
    }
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
