use super::Activity;
use crate::chat_pair::{pending_hint, QuestionKind};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub columns: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pane {
    pub activity: Activity,
    pub hint: Option<String>,
    pub size: Size,
}

impl Pane {
    pub fn new(size: Size) -> Self {
        Self {
            activity: Activity::Idle,
            hint: None,
            size,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    TurnStarted,
    TurnEnded,
    Asked(QuestionKind),
    Answered,
    HoldStarted,
    HoldEnded,
    Resized(Size),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Draw,
}

pub fn step(mut pane: Pane, event: Event, _now: Instant) -> (Pane, Vec<Effect>) {
    match event {
        Event::TurnStarted => pane.activity = pane.activity.turn_started(),
        Event::TurnEnded => pane.activity = pane.activity.turn_ended(),
        Event::Asked(kind) => {
            pane.activity = pane.activity.asked(kind);
            if matches!(pane.activity, Activity::Asking { .. }) {
                pane.hint = Some(pending_hint(kind).to_string());
            }
        }
        Event::Answered => {
            if matches!(pane.activity, Activity::Asking { .. }) {
                pane.hint = None;
            }
            pane.activity = pane.activity.answered();
        }
        Event::HoldStarted => pane.activity = pane.activity.hold_started(),
        Event::HoldEnded => pane.activity = pane.activity.hold_ended(),
        Event::Resized(size) => pane.size = size,
    }
    (pane, vec![Effect::Draw])
}
