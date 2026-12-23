use super::Activity;
use crate::chat_pair::QuestionKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchKey {
    Open,
    Older,
    Newer,
    Type(char),
    Backspace,
    Accept,
    Cancel,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchAction {
    Pass,
    Consumed,
    Accept(String),
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneInput {
    Submit,
    Interrupt,
    Eof,
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneAction {
    Ignore,
    Edit,
    Clear,
    Answer,
    Decline,
    Cancel,
    Detach,
    AnswerDraft,
    MidTurn,
    Send,
}

pub fn pane_action(key: PaneInput, activity: Activity, empty: bool) -> PaneAction {
    match key {
        PaneInput::Text => match (activity, empty) {
            (
                Activity::Asking {
                    kind: QuestionKind::YesNoAlways,
                    ..
                },
                true,
            ) => PaneAction::Answer,
            _ => PaneAction::Edit,
        },
        PaneInput::Submit if empty => PaneAction::Ignore,
        PaneInput::Submit => match activity {
            Activity::Asking { .. } => PaneAction::AnswerDraft,
            Activity::TurnRunning => PaneAction::MidTurn,
            Activity::Idle | Activity::Holding => PaneAction::Send,
        },
        PaneInput::Interrupt if !empty => PaneAction::Clear,
        PaneInput::Interrupt => match activity {
            Activity::Asking { .. } => PaneAction::Decline,
            Activity::TurnRunning | Activity::Holding => PaneAction::Cancel,
            Activity::Idle => PaneAction::Ignore,
        },
        PaneInput::Eof if empty && matches!(activity, Activity::Idle | Activity::Holding) => {
            PaneAction::Detach
        }
        PaneInput::Eof => PaneAction::Ignore,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_pane::Resume;

    #[test]
    fn eof_detaches_only_empty_idle_or_holding() {
        assert_eq!(
            pane_action(PaneInput::Eof, Activity::Idle, true),
            PaneAction::Detach
        );
        for activity in [Activity::Idle, Activity::Holding] {
            assert_eq!(
                pane_action(PaneInput::Eof, activity, false),
                PaneAction::Ignore
            );
        }
        for activity in [
            Activity::TurnRunning,
            Activity::Asking {
                kind: QuestionKind::YesNoAlways,
                resume: Resume::Idle,
            },
        ] {
            for empty in [false, true] {
                assert_eq!(
                    pane_action(PaneInput::Eof, activity, empty),
                    PaneAction::Ignore
                );
            }
        }
        assert_eq!(
            pane_action(PaneInput::Eof, Activity::Holding, true),
            PaneAction::Detach
        );
    }

    #[test]
    fn interrupt_cancels_an_empty_hold() {
        assert_eq!(
            pane_action(PaneInput::Interrupt, Activity::Holding, true),
            PaneAction::Cancel
        );
    }

    #[test]
    fn interrupt_preserves_draft_clearing_and_other_empty_actions() {
        let asking = Activity::Asking {
            kind: QuestionKind::YesNoAlways,
            resume: Resume::Idle,
        };
        for (activity, expected) in [
            (Activity::Idle, PaneAction::Ignore),
            (asking, PaneAction::Decline),
            (Activity::TurnRunning, PaneAction::Cancel),
        ] {
            assert_eq!(pane_action(PaneInput::Interrupt, activity, true), expected);
        }
        for activity in [
            Activity::Holding,
            Activity::Idle,
            asking,
            Activity::TurnRunning,
        ] {
            assert_eq!(
                pane_action(PaneInput::Interrupt, activity, false),
                PaneAction::Clear
            );
        }
    }
}
