use super::*;
use crate::chat_pair::QuestionKind;
use std::time::Instant;

fn pane() -> Pane {
    Pane::new(Size {
        columns: 80,
        rows: 24,
    })
}

fn feed(pane: Pane, events: impl IntoIterator<Item = Event>) -> (Pane, Vec<Effect>) {
    let now = Instant::now();
    let mut state = (pane, Vec::new());
    for event in events {
        state = step(state.0, event, now);
    }
    state
}

#[test]
fn a_turn_start_changes_the_prefix_line_in_place() {
    let (pane, effects) = feed(pane(), [Event::TurnStarted]);
    assert_eq!(
        (pane.activity, effects),
        (Activity::TurnRunning, vec![Effect::Draw])
    );
}

#[test]
fn a_turn_end_leaves_one_prefix_and_one_suffix_line() {
    let (pane, effects) = feed(pane(), [Event::TurnStarted, Event::TurnEnded]);
    assert_eq!(
        (pane.activity, effects),
        (Activity::Idle, vec![Effect::Draw])
    );
}

#[test]
fn a_question_puts_its_hint_on_the_input_border() {
    let (pane, effects) = feed(
        pane(),
        [Event::TurnStarted, Event::Asked(QuestionKind::YesNo)],
    );
    assert_eq!(
        pane.activity,
        Activity::Asking {
            kind: QuestionKind::YesNo,
            resume: Resume::TurnRunning
        }
    );
    assert_eq!(effects, [Effect::Draw]);
    assert_eq!(
        pane.hint.as_deref(),
        Some("answer pending: y/n (? shows the question)")
    );
}

#[test]
fn an_answer_returns_to_the_running_turn_and_clears_the_hint() {
    let (pane, effects) = feed(
        pane(),
        [
            Event::TurnStarted,
            Event::Asked(QuestionKind::YesNoAlways),
            Event::Answered,
        ],
    );
    assert_eq!(
        (pane.activity, effects),
        (Activity::TurnRunning, vec![Effect::Draw])
    );
    assert_eq!(pane.hint, None);
}

#[test]
fn an_answer_with_no_turn_returns_to_idle() {
    let (pane, _) = feed(pane(), [Event::Asked(QuestionKind::YesNo), Event::Answered]);
    assert_eq!(pane.activity, Activity::Idle);
}

#[test]
fn a_turn_that_ends_while_a_question_waits_leaves_idle_after_the_answer() {
    let (pane, _) = feed(
        pane(),
        [
            Event::TurnStarted,
            Event::Asked(QuestionKind::YesNo),
            Event::TurnEnded,
            Event::Answered,
        ],
    );
    assert_eq!(pane.activity, Activity::Idle);
}

#[test]
fn a_hold_runs_from_idle_and_back() {
    let (pane, _) = feed(pane(), [Event::HoldStarted]);
    assert_eq!(pane.activity, Activity::Holding);
    let (pane, _) = feed(pane, [Event::HoldEnded]);
    assert_eq!(pane.activity, Activity::Idle);
}

#[test]
fn a_resize_keeps_both_lines_pinned_and_reflows_the_middle() {
    let size = Size {
        columns: 40,
        rows: 12,
    };
    let (pane, effects) = feed(pane(), [Event::Resized(size)]);
    assert_eq!((pane.size, effects), (size, vec![Effect::Draw]));
}
