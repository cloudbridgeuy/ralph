use crate::chat_pair::QuestionKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resume {
    Idle,
    TurnRunning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Idle,
    TurnRunning,
    Holding,
    Asking { kind: QuestionKind, resume: Resume },
}

impl Activity {
    pub(super) fn turn_started(self) -> Self {
        match self {
            Activity::Idle => Activity::TurnRunning,
            Activity::Asking { kind, .. } => Activity::Asking {
                kind,
                resume: Resume::TurnRunning,
            },
            other => other,
        }
    }

    pub(super) fn turn_ended(self) -> Self {
        match self {
            Activity::TurnRunning => Activity::Idle,
            Activity::Asking { kind, .. } => Activity::Asking {
                kind,
                resume: Resume::Idle,
            },
            other => other,
        }
    }

    pub(super) fn asked(self, kind: QuestionKind) -> Self {
        match self {
            Activity::Idle => Activity::Asking {
                kind,
                resume: Resume::Idle,
            },
            Activity::TurnRunning => Activity::Asking {
                kind,
                resume: Resume::TurnRunning,
            },
            Activity::Asking { resume, .. } => Activity::Asking { kind, resume },
            Activity::Holding => Activity::Holding,
        }
    }

    pub(super) fn answered(self) -> Self {
        match self {
            Activity::Asking {
                resume: Resume::Idle,
                ..
            } => Activity::Idle,
            Activity::Asking {
                resume: Resume::TurnRunning,
                ..
            } => Activity::TurnRunning,
            other => other,
        }
    }

    pub(super) fn hold_started(self) -> Self {
        match self {
            Activity::Idle => Activity::Holding,
            other => other,
        }
    }

    pub(super) fn hold_ended(self) -> Self {
        match self {
            Activity::Holding => Activity::Idle,
            other => other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Drawn,
    EditorOpen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Live,
    Redialing { attempt: u32 },
    Lost,
}

impl Link {
    pub(super) fn wire_lost(self) -> Self {
        match self {
            Link::Live => Link::Redialing { attempt: 1 },
            Link::Redialing { attempt } => Link::Redialing {
                attempt: attempt.saturating_add(1),
            },
            Link::Lost => Link::Lost,
        }
    }

    pub(super) fn redialed(self) -> Self {
        match self {
            Link::Redialing { .. } => Link::Live,
            other => other,
        }
    }

    pub(super) fn gave_up(self) -> Self {
        match self {
            Link::Redialing { .. } => Link::Lost,
            other => other,
        }
    }
}
