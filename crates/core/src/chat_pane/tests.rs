use super::*;
use crate::chat_pair::QuestionKind;
use crate::chat_status::Status;
use std::time::{Duration, Instant};

fn base() -> Instant {
    static BASE: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *BASE.get_or_init(Instant::now)
}

fn at(secs: u64) -> Instant {
    base() + Duration::from_secs(secs)
}

fn pane() -> Pane {
    Pane::new(Size {
        columns: 80,
        rows: 24,
    })
}

fn feed(pane: Pane, events: impl IntoIterator<Item = Event>) -> (Pane, Vec<Effect>) {
    let mut state = (pane, Vec::new());
    for event in events {
        state = step(state.0, event, at(0));
    }
    state
}

fn inbox(report: &str, attention: Attention) -> Event {
    Event::Inbox {
        report: report.to_string(),
        attention,
    }
}

fn unread(count: usize) -> Status {
    Status {
        unread: count,
        ..Status::default()
    }
}

fn toast_texts(pane: &Pane) -> Vec<&str> {
    pane.toasts
        .as_slice()
        .iter()
        .map(|toast| toast.line.as_str())
        .collect()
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

#[test]
fn a_status_change_redraws_the_two_lines_and_adds_no_log_row() {
    let (pane, effects) = feed(pane(), [Event::Status(Box::new(unread(2)))]);
    assert_eq!(effects, [Effect::Draw]);
    assert_eq!(pane.status, Some(unread(2)));
    assert_eq!(pane.log.iter().count(), 0);
}

#[test]
fn a_nap_shows_in_the_prefix_line_not_as_a_new_line() {
    let napping = Status {
        napping: true,
        ..Status::default()
    };
    let (pane, effects) = feed(pane(), [Event::Status(Box::new(napping))]);
    assert_eq!(effects, [Effect::Draw]);
    assert_eq!(pane.status.map(|status| status.napping), Some(true));
    assert_eq!(pane.log.iter().count(), 0);
    assert!(pane.toasts.as_slice().is_empty());
}

#[test]
fn an_inbox_report_becomes_a_toast_and_a_log_line() {
    let (pane, effects) = feed(pane(), [inbox("GUZ-1 done", Attention::Passing)]);
    assert_eq!(effects, [Effect::Draw]);
    assert_eq!(toast_texts(&pane), ["GUZ-1 done"]);
    assert_eq!(
        pane.log.iter().collect::<Vec<_>>(),
        [&LogEntry::Notice("GUZ-1 done".into())]
    );
}

#[test]
fn a_toast_line_keeps_only_the_first_line_of_a_report() {
    let (pane, _) = feed(
        pane(),
        [inbox("GUZ-1 done\nmerged\nnext", Attention::Passing)],
    );
    assert_eq!(toast_texts(&pane), ["GUZ-1 done"]);
    assert_eq!(
        pane.log.iter().collect::<Vec<_>>(),
        [&LogEntry::Notice("GUZ-1 done\nmerged\nnext".into())]
    );
}

#[test]
fn a_report_that_needs_the_person_stays_until_unread_is_zero() {
    let (pane, effects) = feed(pane(), [inbox("question", Attention::Sticky)]);
    assert!(effects.contains(&Effect::Alert));
    let (pane, _) = step(pane, Event::Tick, at(60));
    assert_eq!(toast_texts(&pane), ["question"]);
    let (pane, _) = step(pane, Event::Status(Box::new(unread(1))), at(61));
    assert_eq!(toast_texts(&pane), ["question"]);
    let (pane, effects) = step(pane, Event::Status(Box::new(unread(0))), at(62));
    assert_eq!(effects, [Effect::Draw]);
    assert!(pane.toasts.as_slice().is_empty());
}

#[test]
fn a_toast_expires_after_ten_seconds() {
    let (pane, _) = feed(pane(), [inbox("done", Attention::Passing)]);
    let (pane, effects) = step(pane, Event::Tick, at(9));
    assert_eq!((toast_texts(&pane), effects), (vec!["done"], vec![]));
    let (pane, effects) = step(pane, Event::Tick, at(10));
    assert!(pane.toasts.as_slice().is_empty());
    assert_eq!(effects, [Effect::Draw]);
}

#[test]
fn at_most_three_toasts_show_at_once() {
    let events = ["a", "b", "c", "d"].map(|text| inbox(text, Attention::Passing));
    let (pane, _) = feed(pane(), events);
    assert_eq!(toast_texts(&pane), ["b", "c", "d"]);
    assert_eq!(pane.log.iter().count(), 4);
}

#[test]
fn escape_on_an_empty_draft_dismisses_the_newest_toast() {
    let (pane, _) = feed(
        pane(),
        [
            inbox("a", Attention::Passing),
            inbox("b", Attention::Passing),
        ],
    );
    let (pane, effects) = step(pane, Event::Key(PaneKey::DismissToast), at(0));
    assert_eq!(
        (toast_texts(&pane), effects),
        (vec!["a"], vec![Effect::Draw])
    );
    let (pane, _) = step(pane, Event::Key(PaneKey::DismissToast), at(0));
    let (_, effects) = step(pane, Event::Key(PaneKey::DismissToast), at(0));
    assert_eq!(effects, []);
}

#[test]
fn a_toast_is_recut_to_the_new_width_after_a_resize() {
    let (pane, _) = feed(
        pane(),
        [
            inbox("GUZ-2169 worker reported done", Attention::Passing),
            Event::Resized(Size {
                columns: 8,
                rows: 24,
            }),
        ],
    );
    let toast = &pane.toasts.as_slice()[0];
    assert_eq!(toast.line.fit(pane.size.columns), "GUZ-2169");
}

#[test]
fn a_hold_command_result_shows_as_a_one_line_toast_not_a_printed_line() {
    let line = ToastLine::first_line("hold: on").unwrap();
    let (pane, effects) = feed(pane(), [Event::Changed(line.clone())]);
    assert_eq!(effects, [Effect::Draw]);
    assert_eq!(toast_texts(&pane), ["hold: on"]);
    assert_eq!(
        pane.log.iter().collect::<Vec<_>>(),
        [&LogEntry::Toast(line)]
    );
}

#[test]
fn the_pane_log_holds_only_toasts_and_notices() {
    let (pane, _) = feed(
        pane(),
        [
            Event::Status(Box::new(unread(1))),
            Event::TurnStarted,
            Event::Notice("a\nb".into()),
            Event::Changed(ToastLine::first_line("c").unwrap()),
            Event::Tick,
        ],
    );
    assert_eq!(
        pane.log.iter().collect::<Vec<_>>(),
        [
            &LogEntry::Notice("a\nb".into()),
            &LogEntry::Toast(ToastLine::first_line("c").unwrap())
        ]
    );
}
