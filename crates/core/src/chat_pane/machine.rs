use super::{
    reply_step, Activity, Kept, ReplyEvent, ReplyPhase, Surface, ToastLine, PASSING_LIFETIME,
};
use crate::chat_draft::Draft;
use crate::chat_edit_mode::PromptMode;
use crate::chat_hold_progress::HoldProgress;
use crate::chat_pair::{pending_hint, QuestionKind};
use crate::chat_status::{priority_footer, prompt_footer, truncate_to_width, Route, Status};
use crate::chat_switch::SwitchRequest;
use std::time::Instant;
use unicode_width::UnicodeWidthStr;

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
struct Passing {
    line: ToastLine,
    shown: Instant,
    kept: bool,
    multiline: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuestionLocation {
    Reader,
    Output,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pane {
    pub activity: Activity,
    pub reply: ReplyPhase,
    pub held_workers: Option<HeldWorkers>,
    pub surface: Surface,
    pub status: Option<Status>,
    passing: Option<Passing>,
    pub kept: Kept,
    pub hint: Option<String>,
    question_location: Option<QuestionLocation>,
    pub size: Size,
}

impl Pane {
    pub fn new(size: Size) -> Self {
        Self {
            activity: Activity::Idle,
            reply: ReplyPhase::Inactive,
            held_workers: None,
            surface: Surface::Drawn,
            status: None,
            passing: None,
            kept: Kept::default(),
            hint: None,
            question_location: None,
            size,
        }
    }

    pub fn question_was_relayed(&self) -> bool {
        self.question_location == Some(QuestionLocation::Output)
    }

    pub fn footer_notice(&self) -> Option<&str> {
        self.hint
            .as_deref()
            .or_else(|| self.passing.as_ref().map(|passing| passing.line.as_str()))
    }

    pub fn footer(&self, status: &Status, mode: PromptMode) -> String {
        let width = usize::from(self.size.columns);
        if let Some(hint) = self.hint.as_deref() {
            return priority_footer(hint, width, mode);
        }
        if let Some(passing) = &self.passing {
            let text = passing.line.as_str();
            if passing.kept && (passing.multiline || text.width() > width) {
                let suffix = " · Ctrl+T";
                let preview = truncate_to_width(text, width.saturating_sub(suffix.width()));
                return priority_footer(&format!("{preview}{suffix}"), width, mode);
            }
            return priority_footer(text, width, mode);
        }
        if !status.closes.is_empty() {
            return prompt_footer(None, status, width, mode);
        }
        let unread = self.kept.unread();
        if unread > 0 {
            let noun = if unread == 1 { "notice" } else { "notices" };
            return priority_footer(&format!("{unread} {noun} · Ctrl+T reads"), width, mode);
        }
        prompt_footer(None, status, width, mode)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Status(Box<Status>),
    Notice(String),
    Kept(String),
    Passing(ToastLine),
    TurnStarted,
    TurnEnded,
    Asked(QuestionKind),
    AskedInReader(QuestionKind),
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
        Event::Notice(text) | Event::Kept(text) => post(&mut pane, text, now),
        Event::Passing(line) => {
            pane.passing = Some(Passing {
                line,
                shown: now,
                kept: false,
                multiline: false,
            });
            vec![Effect::Draw]
        }
        Event::Key(PaneKey::DismissPassing) => {
            let cleared = pane.passing.take().is_some();
            draw_if(pane.kept.mark_read() || cleared)
        }
        Event::Tick => draw_if(
            pane.passing
                .take_if(|passing| now.saturating_duration_since(passing.shown) >= PASSING_LIFETIME)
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
        Event::Asked(kind) | Event::AskedInReader(kind) => {
            end_hold(&mut pane);
            pane.activity = pane.activity.asked(kind);
            if matches!(pane.activity, Activity::Asking { .. }) {
                pane.reply = reply_step(pane.reply, kind, false, ReplyEvent::Ask).0;
                pane.hint = Some(pending_hint(kind).to_string());
                pane.question_location = Some(if matches!(event, Event::AskedInReader(_)) {
                    pane.kept.open(None);
                    QuestionLocation::Reader
                } else {
                    QuestionLocation::Output
                });
            }
            vec![Effect::Draw]
        }
        Event::Answered => {
            if let Activity::Asking { kind, .. } = pane.activity {
                pane.reply = reply_step(pane.reply, kind, false, ReplyEvent::Answered).0;
                pane.hint = None;
                pane.question_location = None;
                pane.kept.close();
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
            if draft.is_some() {
                pane.kept.close();
            }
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

fn post(pane: &mut Pane, text: String, now: Instant) -> Vec<Effect> {
    let Some(line) = ToastLine::first_line(&text) else {
        return Vec::new();
    };
    let multiline = text.contains('\n');
    pane.kept.push(text);
    pane.passing = Some(Passing {
        line,
        shown: now,
        kept: true,
        multiline,
    });
    vec![Effect::Draw]
}
