use super::{Activity, LogEntry, PaneLog, Surface, ToastLine, PASSING_LIFETIME};
use crate::chat_draft::Draft;
use crate::chat_hold_progress::HoldProgress;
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
    DismissPassing,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HeldWorkers {
    pub since: Instant,
    pub workers: Vec<HoldProgress>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pane {
    pub activity: Activity,
    pub held_workers: Option<HeldWorkers>,
    pub surface: Surface,
    pub status: Option<Status>,
    passing: Option<(ToastLine, Instant)>,
    pub log: PaneLog<LogEntry>,
    pub hint: Option<String>,
    pub size: Size,
}

impl Pane {
    pub fn new(size: Size) -> Self {
        Self {
            activity: Activity::Idle,
            held_workers: None,
            surface: Surface::Drawn,
            status: None,
            passing: None,
            log: PaneLog::default(),
            hint: None,
            size,
        }
    }

    pub fn footer_notice(&self) -> Option<&str> {
        self.hint
            .as_deref()
            .or_else(|| self.passing.as_ref().map(|(line, _)| line.as_str()))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Status(Box<Status>),
    Notice(String),
    Changed(ToastLine),
    Passing(ToastLine),
    TurnStarted,
    TurnEnded,
    Asked(QuestionKind),
    Answered,
    HoldStarted,
    HeldWorkers(Vec<HoldProgress>),
    HoldEnded,
    Resized(Size),
    Key(PaneKey),
    OpenEditor,
    EditorClosed(Option<Draft>),
    Tick,
    Command(Box<Route>),
    Switch(SwitchRequest),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Draw,
    SetDraft(Draft),
    Suspend,
    Command(Box<Route>),
    Switch(SwitchRequest),
}

pub fn step(mut pane: Pane, event: Event, now: Instant) -> (Pane, Vec<Effect>) {
    let mut effects = match event {
        Event::Status(status) => {
            pane.status = Some(*status);
            vec![Effect::Draw]
        }
        Event::Notice(text) => post(&mut pane, text),
        Event::Changed(line) | Event::Passing(line) => {
            pane.passing = Some((line, now));
            vec![Effect::Draw]
        }
        Event::Key(PaneKey::DismissPassing) => draw_if(pane.passing.take().is_some()),
        Event::Tick => draw_if(
            pane.passing
                .take_if(|(_, shown)| now.saturating_duration_since(*shown) >= PASSING_LIFETIME)
                .is_some(),
        ),
        Event::TurnStarted => {
            end_hold(&mut pane);
            pane.activity = pane.activity.turn_started();
            vec![Effect::Draw]
        }
        Event::TurnEnded => {
            pane.activity = pane.activity.turn_ended();
            vec![Effect::Draw]
        }
        Event::Asked(kind) => {
            end_hold(&mut pane);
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
            if pane.activity == Activity::Idle {
                pane.held_workers = Some(HeldWorkers {
                    since: now,
                    workers: Vec::new(),
                });
                pane.activity = pane.activity.hold_started();
            }
            vec![Effect::Draw]
        }
        Event::HeldWorkers(workers) => {
            if let Some(held) = pane
                .held_workers
                .as_mut()
                .filter(|_| pane.activity == Activity::Holding)
            {
                held.workers = workers;
                vec![Effect::Draw]
            } else {
                Vec::new()
            }
        }
        Event::HoldEnded => {
            end_hold(&mut pane);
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
        Event::Command(route) => vec![Effect::Command(route)],
        Event::Switch(request) => vec![Effect::Switch(request)],
    };
    if pane.surface == Surface::EditorOpen {
        effects.retain(|effect| !matches!(effect, Effect::Draw));
    }
    (pane, effects)
}

fn end_hold(pane: &mut Pane) {
    pane.held_workers = None;
    pane.activity = pane.activity.hold_ended();
}

fn draw_if(changed: bool) -> Vec<Effect> {
    if changed {
        vec![Effect::Draw]
    } else {
        Vec::new()
    }
}

fn post(pane: &mut Pane, text: String) -> Vec<Effect> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    pane.log.push(LogEntry::Notice(text));
    vec![Effect::Draw]
}
