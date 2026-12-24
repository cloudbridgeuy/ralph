use super::Activity;
use crate::chat_pair::QuestionKind;

use crate::worker::Choice;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyFocus {
    Prompt,
    Review,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyPhase {
    Inactive,
    Drawing(ReplyFocus),
    Draining(ReplyFocus),
    Ready(ReplyFocus),
    Selected(ReplyFocus, Choice),
    SettlingDraw,
    SettlingDrain,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyEvent {
    Ask,
    Drawn,
    Drained,
    Disarm,
    Review,
    Text(char),
    Paste,
    Enter,
    Other,
    Cancel,
    Answered,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyEffect {
    None,
    Edit,
    Flush(char),
    FlushThenEdit(char),
    Redraw,
    Answer(Choice),
}

pub fn reply_choice_key(choice: Choice) -> char {
    match choice {
        Choice::AllowOnce => 'y',
        Choice::Deny => 'n',
        Choice::AllowAlways => 'a',
    }
}

pub fn reply_choice(kind: QuestionKind, text: &str) -> Option<Choice> {
    match text {
        "y" => Some(Choice::AllowOnce),
        "n" => Some(Choice::Deny),
        "a" if kind == QuestionKind::YesNoAlways => Some(Choice::AllowAlways),
        _ => None,
    }
}

pub fn reply_step(
    phase: ReplyPhase,
    kind: QuestionKind,
    empty: bool,
    event: ReplyEvent,
) -> (ReplyPhase, ReplyEffect) {
    use ReplyEffect as Effect;
    use ReplyEvent as Key;
    use ReplyFocus as Focus;
    use ReplyPhase as Phase;
    match (phase, event) {
        (_, Key::Ask) => (Phase::Drawing(Focus::Prompt), Effect::None),
        (_, Key::Answered) => (Phase::SettlingDraw, Effect::None),
        (Phase::Drawing(f), Key::Drawn) => (Phase::Draining(f), Effect::None),
        (Phase::Draining(f), Key::Drained) => (Phase::Ready(f), Effect::None),
        (Phase::SettlingDraw, Key::Drawn) => (Phase::SettlingDrain, Effect::None),
        (Phase::SettlingDrain, Key::Drained) => (Phase::Inactive, Effect::None),
        (Phase::SettlingDrain, Key::Disarm) => (Phase::SettlingDraw, Effect::None),
        (Phase::Drawing(f) | Phase::Draining(f) | Phase::Ready(f), Key::Disarm) => {
            (Phase::Drawing(f), Effect::None)
        }
        (Phase::Selected(f, c), Key::Disarm) => (
            Phase::Drawing(f),
            if f == Focus::Prompt {
                Effect::Flush(reply_choice_key(c))
            } else {
                Effect::None
            },
        ),
        (Phase::Ready(Focus::Prompt), Key::Review) if !empty => {
            (Phase::Drawing(Focus::Review), Effect::Redraw)
        }
        (Phase::Ready(Focus::Review) | Phase::Selected(Focus::Review, _), Key::Review) => {
            (Phase::Drawing(Focus::Review), Effect::Redraw)
        }
        (Phase::Selected(_, c), Key::Enter) => (Phase::SettlingDraw, Effect::Answer(c)),
        (Phase::Selected(Focus::Prompt, c), Key::Text(_) | Key::Paste) => (
            Phase::Ready(Focus::Prompt),
            Effect::FlushThenEdit(reply_choice_key(c)),
        ),
        (Phase::Selected(Focus::Review, _), Key::Paste) => {
            (Phase::Ready(Focus::Prompt), Effect::Edit)
        }
        (Phase::Selected(_, _), Key::Cancel) => (Phase::Ready(Focus::Prompt), Effect::None),
        (Phase::Selected(f, _), Key::Text(_) | Key::Other | Key::Review) => {
            (Phase::Ready(f), Effect::None)
        }
        (Phase::Ready(f), Key::Text(c)) if f == Focus::Review || empty => {
            let mut bytes = [0; 4];
            let choice = reply_choice(kind, c.encode_utf8(&mut bytes));
            match choice {
                Some(c) => (Phase::Selected(f, c), Effect::None),
                None if f == Focus::Prompt => (phase, Effect::Edit),
                None => (phase, Effect::None),
            }
        }
        (Phase::Ready(_), Key::Paste) => (Phase::Ready(Focus::Prompt), Effect::Edit),
        (Phase::Ready(Focus::Prompt), Key::Text(_)) => (phase, Effect::Edit),
        (Phase::Ready(Focus::Review), Key::Cancel) => (Phase::Ready(Focus::Prompt), Effect::None),
        (Phase::Drawing(_), Key::Text(_) | Key::Paste) => {
            (Phase::Drawing(Focus::Prompt), Effect::Edit)
        }
        (Phase::Draining(_), Key::Text(_) | Key::Paste) => {
            (Phase::Draining(Focus::Prompt), Effect::Edit)
        }
        (Phase::Drawing(Focus::Review), Key::Cancel) => {
            (Phase::Drawing(Focus::Prompt), Effect::None)
        }
        (Phase::Draining(Focus::Review), Key::Cancel) => {
            (Phase::Draining(Focus::Prompt), Effect::None)
        }
        _ => (phase, Effect::None),
    }
}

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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneAction {
    Ignore,
    Clear,
    Decline,
    Cancel,
    Detach,
    MidTurn,
    Send,
}

pub fn pane_action(key: PaneInput, activity: Activity, empty: bool) -> PaneAction {
    match key {
        PaneInput::Submit if empty => PaneAction::Ignore,
        PaneInput::Submit => match activity {
            Activity::Asking { .. } => PaneAction::Ignore,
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
    fn every_short_key_order_requires_ready() {
        use crate::worker::Choice;

        let events = [
            ReplyEvent::Ask,
            ReplyEvent::Drawn,
            ReplyEvent::Drained,
            ReplyEvent::Review,
            ReplyEvent::Text('y'),
            ReplyEvent::Enter,
            ReplyEvent::Paste,
            ReplyEvent::Cancel,
        ];
        for kind in [QuestionKind::YesNo, QuestionKind::YesNoAlways] {
            for initial_empty in [true, false] {
                for initial_review in [false, true] {
                    for mut sequence in 0..8usize.pow(6) {
                        let mut phase = if initial_review {
                            ReplyPhase::Drawing(ReplyFocus::Review)
                        } else {
                            ReplyPhase::Inactive
                        };
                        let mut empty = initial_empty;
                        let mut review = initial_review;
                        let mut drawing = initial_review;
                        let mut drawn = false;
                        let mut ready = false;
                        let mut selected = false;
                        for _ in 0..6 {
                            let event = events[sequence % events.len()];
                            sequence /= events.len();
                            let (next, effect) = reply_step(phase, kind, empty, event);
                            if let ReplyEffect::Answer(choice) = effect {
                                assert_eq!(choice, Choice::AllowOnce);
                                assert!(selected && ready && (review || empty));
                                assert!(matches!(event, ReplyEvent::Enter));
                                ready = false;
                                selected = false;
                            } else {
                                match event {
                                    ReplyEvent::Ask => {
                                        review = false;
                                        drawing = true;
                                        drawn = false;
                                        ready = false;
                                        selected = false;
                                    }
                                    ReplyEvent::Drawn if drawing => {
                                        drawing = false;
                                        drawn = true;
                                    }
                                    ReplyEvent::Drained if drawn => {
                                        drawn = false;
                                        ready = true;
                                    }
                                    ReplyEvent::Review if ready && !review && !empty => {
                                        review = true;
                                        drawing = true;
                                        drawn = false;
                                        ready = false;
                                        selected = false;
                                    }
                                    ReplyEvent::Text('y')
                                        if ready && (review || empty) && !selected =>
                                    {
                                        selected = true
                                    }
                                    ReplyEvent::Text(_) => {
                                        if !review || !ready {
                                            empty = false;
                                        }
                                        if !ready {
                                            review = false;
                                        }
                                        selected = false;
                                    }
                                    ReplyEvent::Paste => {
                                        empty = false;
                                        review = false;
                                        selected = false;
                                    }
                                    ReplyEvent::Cancel => {
                                        review = false;
                                        selected = false;
                                    }
                                    ReplyEvent::Enter => selected = false,
                                    _ => {}
                                }
                            }
                            phase = next;
                        }
                    }
                }
            }
            let mut phase = ReplyPhase::Inactive;
            for event in [
                ReplyEvent::Ask,
                ReplyEvent::Drawn,
                ReplyEvent::Drained,
                ReplyEvent::Review,
                ReplyEvent::Drawn,
                ReplyEvent::Drained,
                ReplyEvent::Text('y'),
            ] {
                (phase, _) = reply_step(phase, kind, false, event);
            }
            assert_eq!(
                reply_step(phase, kind, false, ReplyEvent::Enter).1,
                ReplyEffect::Answer(Choice::AllowOnce)
            );
            let mut phase = ReplyPhase::Inactive;
            for event in [
                ReplyEvent::Ask,
                ReplyEvent::Drawn,
                ReplyEvent::Drained,
                ReplyEvent::Text('y'),
                ReplyEvent::Drawn,
                ReplyEvent::Drained,
            ] {
                (phase, _) = reply_step(phase, kind, true, event);
            }
            assert_eq!(
                reply_step(phase, kind, true, ReplyEvent::Enter).1,
                ReplyEffect::Answer(Choice::AllowOnce)
            );
        }
        for (kind, expected) in [
            (QuestionKind::YesNo, false),
            (QuestionKind::YesNoAlways, true),
        ] {
            let mut phase = ReplyPhase::Inactive;
            for event in [
                ReplyEvent::Ask,
                ReplyEvent::Drawn,
                ReplyEvent::Drained,
                ReplyEvent::Text('a'),
            ] {
                (phase, _) = reply_step(phase, kind, true, event);
            }
            assert_eq!(
                reply_step(phase, kind, true, ReplyEvent::Enter).1
                    == ReplyEffect::Answer(Choice::AllowAlways),
                expected
            );
        }
    }

    #[test]
    fn draft_submit_never_answers() {
        for kind in [QuestionKind::YesNo, QuestionKind::YesNoAlways] {
            assert_eq!(
                pane_action(
                    PaneInput::Submit,
                    Activity::Asking {
                        kind,
                        resume: Resume::Idle
                    },
                    false,
                ),
                PaneAction::Ignore
            );
        }
    }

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
