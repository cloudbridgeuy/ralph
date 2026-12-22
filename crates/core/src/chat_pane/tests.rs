use super::*;
use crate::chat_draft::Draft;
use crate::chat_pair::QuestionKind;
use crate::chat_status::{route_input, EmptySubmit, Route, Status};
use crate::chat_switch::SwitchRequest;
use std::collections::BTreeSet;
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

fn notice(text: &str) -> Event {
    Event::Notice(text.to_string())
}

fn changed(text: &str) -> Event {
    Event::Changed(ToastLine::first_line(text).unwrap())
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
fn an_inbox_count_change_shows_only_in_the_suffix_line_with_no_toast_or_log_row() {
    let (pane, effects) = feed(
        pane(),
        [
            Event::Status(Box::new(unread(1))),
            Event::Status(Box::new(unread(3))),
        ],
    );
    assert_eq!(effects, [Effect::Draw]);
    assert_eq!(pane.status, Some(unread(3)));
    assert!(pane.toasts.as_slice().is_empty());
    assert_eq!(pane.log.iter().count(), 0);
}

#[test]
fn inbox_mode_shows_only_as_a_pill_with_no_toast_or_log_row() {
    let (pane, _) = feed(pane(), [Event::Status(Box::new(unread(1)))]);
    let status = pane.status.clone().unwrap_or_default();
    assert_eq!(
        crate::status_mode::mode(&status),
        crate::status_mode::Mode::Inbox
    );
    assert!(pane.toasts.as_slice().is_empty());
    assert_eq!(pane.log.iter().count(), 0);
}

#[test]
fn a_redial_clears_the_gave_up_toast() {
    let (pane, _) = feed(pane(), [Event::WireLost, Event::GaveUp("refused".into())]);
    let (pane, _) = step(pane, Event::Tick, at(60));
    assert_eq!(pane.toasts.as_slice().len(), 1);
    let (pane, effects) = step(pane, Event::Redialed, at(61));
    assert_eq!(effects, [Effect::Draw]);
    assert!(pane.toasts.as_slice().is_empty());
}

#[test]
fn a_toast_expires_after_ten_seconds() {
    let (pane, _) = feed(pane(), [changed("done")]);
    let (pane, effects) = step(pane, Event::Tick, at(9));
    assert_eq!((toast_texts(&pane), effects), (vec!["done"], vec![]));
    let (pane, effects) = step(pane, Event::Tick, at(10));
    assert!(pane.toasts.as_slice().is_empty());
    assert_eq!(effects, [Effect::Draw]);
}

#[test]
fn at_most_three_toasts_show_at_once() {
    let events = ["a", "b", "c", "d"].map(changed);
    let (pane, _) = feed(pane(), events);
    assert_eq!(toast_texts(&pane), ["b", "c", "d"]);
}

#[test]
fn escape_on_an_empty_draft_dismisses_the_newest_toast() {
    let (pane, _) = feed(pane(), [changed("a"), changed("b")]);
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
            changed("GUZ-2169 worker reported done"),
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
    let (pane, effects) = feed(pane(), [Event::Changed(line)]);
    assert_eq!(effects, [Effect::Draw]);
    assert_eq!(toast_texts(&pane), ["hold: on"]);
}

#[test]
fn the_pane_log_holds_only_notices() {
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
        [&LogEntry::Notice("a\nb".into())]
    );
}

fn route(line: &str) -> Route {
    route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new())
}

fn draft(text: &str) -> Draft {
    Draft::parse(text).unwrap()
}

#[test]
fn ctrl_g_suspends_the_screen_for_the_editor() {
    let (pane, effects) = feed(pane(), [Event::OpenEditor]);
    assert_eq!(
        (pane.surface, effects),
        (Surface::EditorOpen, vec![Effect::Suspend])
    );
}

#[test]
fn ctrl_g_puts_the_edited_text_back_into_the_draft() {
    let (pane, effects) = feed(
        pane(),
        [Event::OpenEditor, Event::EditorClosed(Some(draft("hello")))],
    );
    assert_eq!(pane.surface, Surface::Drawn);
    assert_eq!(effects, [Effect::SetDraft(draft("hello")), Effect::Draw]);
}

#[test]
fn an_empty_editor_result_keeps_the_draft() {
    let (pane, effects) = feed(pane(), [Event::OpenEditor, Event::EditorClosed(None)]);
    assert_eq!(
        (pane.surface, effects),
        (Surface::Drawn, vec![Effect::Draw])
    );
}

#[test]
fn a_closed_editor_that_was_never_opened_changes_nothing() {
    let (pane, effects) = feed(pane(), [Event::EditorClosed(Some(draft("x")))]);
    assert_eq!((pane.surface, effects), (Surface::Drawn, vec![]));
}

#[test]
fn a_status_change_during_the_editor_draws_when_it_closes() {
    let (pane, effects) = feed(
        pane(),
        [Event::OpenEditor, Event::Status(Box::new(unread(1)))],
    );
    assert_eq!(effects, []);
    assert_eq!(pane.status, Some(unread(1)));
    let (_, effects) = step(pane, Event::EditorClosed(None), at(0));
    assert_eq!(effects, [Effect::Draw]);
}

#[test]
fn a_lost_wire_marks_the_prefix_line_reconnecting() {
    let (pane, effects) = feed(pane(), [Event::WireLost]);
    assert_eq!(
        (pane.link, effects),
        (Link::Redialing { attempt: 1 }, vec![Effect::Draw])
    );
    let (pane, _) = feed(pane, [Event::WireLost]);
    assert_eq!(pane.link, Link::Redialing { attempt: 2 });
    let (pane, _) = feed(pane, [Event::Redialed]);
    assert_eq!(pane.link, Link::Live);
}

#[test]
fn giving_up_on_serve_leaves_a_sticky_toast() {
    let (pane, effects) = feed(pane(), [Event::WireLost, Event::GaveUp("refused".into())]);
    assert_eq!(pane.link, Link::Lost);
    assert!(effects.contains(&Effect::Alert));
    let toast = &pane.toasts.as_slice()[0];
    assert_eq!(toast.attention, Attention::Sticky);
    assert!(toast.line.as_str().contains("refused"));
}

#[test]
fn a_workers_command_during_a_turn_is_handed_on_at_once() {
    let workers = route("/workers");
    assert!(workers.runs_mid_turn());
    let (pane, effects) = feed(
        pane(),
        [
            Event::TurnStarted,
            Event::Command(Box::new(workers.clone())),
        ],
    );
    assert_eq!(
        (pane.activity, effects),
        (
            Activity::TurnRunning,
            vec![Effect::Command(Box::new(workers))]
        )
    );
}

#[test]
fn a_hold_command_during_a_turn_is_handed_on_at_once_not_queued() {
    let hold = route("/hold");
    assert!(!hold.runs_mid_turn());
    let (pane, effects) = feed(
        pane(),
        [Event::TurnStarted, Event::Command(Box::new(hold.clone()))],
    );
    assert_eq!(
        (pane.activity, effects),
        (Activity::TurnRunning, vec![Effect::Command(Box::new(hold))])
    );
}

#[test]
fn a_thread_switch_during_a_turn_is_handed_on_at_once_not_queued() {
    let (pane, effects) = feed(
        pane(),
        [Event::TurnStarted, Event::Switch(SwitchRequest::Main)],
    );
    assert_eq!(
        (pane.activity, effects),
        (
            Activity::TurnRunning,
            vec![Effect::Switch(SwitchRequest::Main)]
        )
    );
}

#[test]
fn a_command_while_a_question_waits_is_handed_on_at_once() {
    let workers = route("/workers");
    let (pane, effects) = feed(
        pane(),
        [
            Event::TurnStarted,
            Event::Asked(QuestionKind::YesNo),
            Event::Command(Box::new(workers.clone())),
        ],
    );
    assert!(matches!(pane.activity, Activity::Asking { .. }));
    assert_eq!(effects, [Effect::Command(Box::new(workers))]);
}

#[test]
fn a_turn_end_hands_on_no_command_typed_during_the_turn() {
    let (pane, effects) = feed(
        pane(),
        [
            Event::TurnStarted,
            Event::Command(Box::new(route("/hold"))),
            Event::TurnEnded,
        ],
    );
    assert_eq!(
        (pane.activity, effects),
        (Activity::Idle, vec![Effect::Draw])
    );
}

fn every_event() -> Vec<Event> {
    vec![
        Event::Status(Box::new(unread(0))),
        notice("report"),
        Event::TurnStarted,
        Event::TurnEnded,
        Event::OpenEditor,
        Event::EditorClosed(Some(draft("edited"))),
        Event::Command(Box::new(route("/hold"))),
        Event::WireLost,
    ]
}

fn walk(pane: &Pane, left: usize, events: &[Event]) {
    if left == 0 {
        return;
    }
    for event in events {
        let (next, effects) = step(pane.clone(), event.clone(), at(0));
        assert!(next.toasts.as_slice().len() <= MAX_TOASTS, "{event:?}");
        if next.surface == Surface::EditorOpen {
            assert!(!effects.contains(&Effect::Draw), "{event:?}");
        }
        let set_draft = effects.iter().any(|e| matches!(e, Effect::SetDraft(_)));
        let from_close =
            matches!(event, Event::EditorClosed(Some(_))) && pane.surface == Surface::EditorOpen;
        assert_eq!(set_draft, from_close, "{event:?}");
        if let Event::Command(route) = event {
            assert_eq!(effects, [Effect::Command(route.clone())]);
        }
        if matches!(event, Event::TurnEnded) {
            assert!(!effects
                .iter()
                .any(|e| matches!(e, Effect::Command(_) | Effect::Switch(_))));
        }
        walk(&next, left - 1, events);
    }
}

#[test]
fn every_event_order_keeps_the_toasts_bounded_and_the_effects_in_step() {
    walk(&pane(), 5, &every_event());
}

#[test]
fn a_notice_shows_once_in_full_in_the_log_and_not_as_a_toast() {
    let table = "┌──────┐\n│ main │\n└──────┘";
    let (pane, effects) = feed(pane(), [notice(table)]);
    assert_eq!(effects, [Effect::Draw]);
    assert!(pane.toasts.as_slice().is_empty());
    assert_eq!(
        pane.log.iter().collect::<Vec<_>>(),
        [&LogEntry::Notice(table.into())]
    );
}

#[test]
fn a_changed_line_shows_once_as_a_toast_and_not_in_the_log() {
    let line = ToastLine::first_line("hold: on").unwrap();
    let (pane, _) = feed(pane(), [Event::Changed(line)]);
    assert_eq!(toast_texts(&pane), ["hold: on"]);
    assert_eq!(pane.log.iter().count(), 0);
}

fn held_worker() -> crate::chat_hold_progress::HoldProgress {
    crate::chat_hold_progress::HoldProgress {
        id: crate::worker::WorkerId::parse("W1").unwrap(),
        harness: crate::worker::HarnessId::Codex,
        model: None,
        activity: None,
        rebase: None,
        commits: None,
        status: None,
    }
}

fn walk_hold(pane: &Pane, left: usize) {
    if left == 0 {
        return;
    }
    let events = [
        Event::HoldStarted,
        Event::HeldWorkers(vec![held_worker()]),
        Event::HeldWorkers(vec![]),
        Event::HoldEnded,
        Event::Asked(QuestionKind::YesNo),
        Event::TurnStarted,
        Event::WireLost,
        Event::Answered,
        Event::TurnEnded,
    ];
    for event in events {
        let (next, _) = step(pane.clone(), event.clone(), at(1));
        assert_eq!(
            next.held_workers.is_some(),
            next.activity == Activity::Holding,
            "{event:?}"
        );
        match event {
            Event::HoldStarted if pane.activity == Activity::Idle => {
                assert_eq!(next.held_workers.as_ref().unwrap().since, at(1));
                assert!(next.held_workers.as_ref().unwrap().workers.is_empty());
            }
            Event::HeldWorkers(ref workers) if pane.activity == Activity::Holding => {
                let held = next.held_workers.as_ref().unwrap();
                assert_eq!(&held.workers, workers);
                assert_eq!(held.since, pane.held_workers.as_ref().unwrap().since);
            }
            Event::HeldWorkers(_) => assert_eq!(next.held_workers, pane.held_workers),
            Event::HoldEnded | Event::Asked(_) | Event::TurnStarted | Event::WireLost => {
                assert!(next.held_workers.is_none());
            }
            _ => {}
        }
        walk_hold(&next, left - 1);
    }
}

#[test]
fn held_worker_event_sequences_through_five_steps() {
    walk_hold(&pane(), 5);
}
