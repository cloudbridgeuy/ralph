use super::*;
use crate::chat_draft::Draft;
use crate::chat_edit_mode::PromptMode;
use crate::chat_hold::HoldFilter;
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

fn changed(text: &str) -> Event {
    Event::Passing(ToastLine::first_line(text).unwrap())
}

fn unread(count: usize) -> Status {
    Status {
        unread: count,
        ..Status::default()
    }
}

fn rendered(pane: &Pane) -> String {
    rendered_for(pane, HoldInput::Empty)
}

fn rendered_for(pane: &Pane, input: HoldInput) -> String {
    pane.footer(&Status::default(), PromptMode::Emacs, input)
}

fn report_hold(filter: HoldFilter, since: Instant) -> Event {
    Event::HoldStarted(HoldWait::Report { filter, since })
}

fn resized(pane: Pane, columns: u16) -> Pane {
    let rows = pane.size.rows;
    step(pane, Event::Resized(Size { columns, rows }), at(0)).0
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
    let (pane, _) = feed(pane(), [report_hold(HoldFilter::Any, at(0))]);
    assert_eq!(pane.activity, Activity::Holding);
    let (pane, _) = feed(pane, [Event::HoldEnded]);
    assert_eq!(pane.activity, Activity::Idle);
}

#[test]
fn hold_footer_keeps_target_and_end_key_when_notices_expire() {
    let (pane, _) = feed(
        pane(),
        [
            report_hold(HoldFilter::Source("site-additions".into()), at(0)),
            Event::Kept("first".into()),
            Event::Kept("second".into()),
        ],
    );
    let (pane, _) = step(pane, Event::Tick, at(10));
    for columns in [44, 80, 120] {
        let pane = resized(pane.clone(), columns);
        let expected = if columns == 44 {
            "holding site-additions · Ctrl-C ends"
        } else {
            "holding site-additions · Ctrl-C ends · 2 notices Ctrl+T"
        };
        assert_eq!(rendered(&pane), expected, "{columns}");
    }
}

#[test]
fn bare_hold_footer_explains_what_ends_the_wait() {
    let (pane, _) = feed(pane(), [report_hold(HoldFilter::Any, at(0))]);
    assert_eq!(rendered(&pane), "holding any report · Ctrl-C ends");
    assert_eq!(rendered(&resized(pane, 25)), "Ctrl-C ends");
}

#[test]
fn hold_footer_compacts_multiple_and_long_targets() {
    let (multiple, _) = feed(
        pane(),
        [report_hold(
            HoldFilter::Set(vec!["site-additions".into(), "other".into()]),
            at(0),
        )],
    );
    assert_eq!(
        rendered(&multiple),
        "holding site-additions other · Ctrl-C ends"
    );
    assert_eq!(rendered(&resized(multiple, 25)), "Ctrl-C ends");

    let (long, _) = feed(
        pane(),
        [report_hold(HoldFilter::Source("a".repeat(100)), at(0))],
    );
    for columns in [44, 80, 120] {
        let shown = rendered(&resized(long.clone(), columns));
        assert_eq!(shown, "holding 1 target · Ctrl-C ends", "{columns}");
        assert!(unicode_width::UnicodeWidthStr::width(shown.as_str()) <= usize::from(columns));
    }
}

#[test]
fn hold_footer_preserves_target_order_and_compacts_only_the_whole_list() {
    let (held, _) = feed(
        pane(),
        [report_hold(
            HoldFilter::Set(vec!["GUZ-2247".into(), "GUZ-2298".into()]),
            at(0),
        )],
    );
    for columns in [39, 44, 80, 120] {
        assert_eq!(
            rendered(&resized(held.clone(), columns)),
            "holding GUZ-2247 GUZ-2298 · Ctrl-C ends",
            "{columns}"
        );
    }
    assert_eq!(
        rendered(&resized(held.clone(), 38)),
        "holding 2 targets · Ctrl-C ends"
    );
    assert_eq!(
        rendered_for(&resized(held.clone(), 47), HoldInput::Draft),
        "holding GUZ-2247 GUZ-2298 · Ctrl-C clears draft"
    );
    assert_eq!(
        rendered_for(&resized(held, 46), HoldInput::Draft),
        "holding 2 targets · Ctrl-C clears draft"
    );
    let (held, _) = feed(
        pane(),
        [report_hold(
            HoldFilter::Set(vec!["zeta".into(), "alpha".into(), "middle".into()]),
            at(0),
        )],
    );
    assert_eq!(rendered(&held), "holding zeta alpha middle · Ctrl-C ends");
}

#[test]
fn hold_footer_keeps_all_target_names_before_notices() {
    let (held, _) = feed(
        pane(),
        [
            report_hold(
                HoldFilter::Set(vec!["GUZ-2247".into(), "GUZ-2298".into()]),
                at(0),
            ),
            Event::Kept("first".into()),
            Event::Kept("second".into()),
        ],
    );
    let (held, _) = step(held, Event::Tick, at(10));
    assert_eq!(
        rendered(&resized(held.clone(), 44)),
        "holding GUZ-2247 GUZ-2298 · Ctrl-C ends"
    );
    assert_eq!(
        rendered(&resized(held, 80)),
        "holding GUZ-2247 GUZ-2298 · Ctrl-C ends · 2 notices Ctrl+T"
    );
}

#[test]
fn hold_footer_describes_interrupt_for_input_focus() {
    let (pane, _) = feed(pane(), [report_hold(HoldFilter::Any, at(0))]);
    assert_eq!(
        rendered_for(&pane, HoldInput::Draft),
        "holding any report · Ctrl-C clears draft"
    );
    assert_eq!(
        rendered_for(&pane, HoldInput::Search),
        "holding any report · Ctrl-C exits search"
    );
}

#[test]
fn hold_footer_yields_to_toasts_and_questions_and_clears_when_hold_ends() {
    let (held, _) = feed(
        pane(),
        [report_hold(HoldFilter::Any, at(0)), changed("saved")],
    );
    assert_eq!(rendered(&held), "saved");
    let (held, _) = step(held, Event::Tick, at(10));
    assert_eq!(rendered(&held), "holding any report · Ctrl-C ends");
    let (asked, _) = step(
        held.clone(),
        Event::Asked(QuestionKind::YesNoAlways),
        at(11),
    );
    assert_eq!(
        rendered(&asked),
        crate::chat_pair::pending_hint(QuestionKind::YesNoAlways)
    );
    let (answered, _) = step(asked, Event::Answered, at(12));
    assert_eq!(rendered(&answered), rendered(&pane()));
    let (ended, _) = step(held.clone(), Event::HoldEnded, at(11));
    assert_eq!(rendered(&ended), rendered(&pane()));
    let (working, _) = step(held, Event::TurnStarted, at(11));
    assert_eq!(rendered(&working), rendered(&pane()));
}

#[test]
fn a_tour_keeps_the_normal_footer() {
    let (tour, _) = feed(
        pane(),
        [Event::HoldStarted(HoldWait::Tour { since: at(0) })],
    );
    assert_eq!(tour.activity, Activity::Holding);
    assert_eq!(rendered(&tour), rendered(&pane()));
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
    assert_eq!(pane.kept.iter().count(), 0);
}

#[test]
fn a_nap_shows_in_the_prefix_line_not_as_a_new_line() {
    let napping = Status {
        napping: true,
        ..Status::default()
    };
    let (pane, effects) = feed(pane(), [Event::Status(Box::new(napping))]);
    assert_eq!(effects, [Effect::Draw]);
    assert_eq!(
        pane.status.as_ref().map(|status| status.napping),
        Some(true)
    );
    assert_eq!(pane.kept.iter().count(), 0);
    assert_eq!(pane.footer_notice(), None);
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
    assert_eq!(pane.footer_notice(), None);
    assert_eq!(pane.kept.iter().count(), 0);
}

#[test]
fn inbox_mode_shows_only_as_a_pill_with_no_toast_or_log_row() {
    let (pane, _) = feed(pane(), [Event::Status(Box::new(unread(1)))]);
    let status = pane.status.clone().unwrap_or_default();
    assert_eq!(
        crate::status_mode::mode(&status),
        crate::status_mode::Mode::Inbox
    );
    assert_eq!(pane.footer_notice(), None);
    assert_eq!(pane.kept.iter().count(), 0);
}

#[test]
fn a_passing_message_replaces_the_key_hints_for_ten_seconds() {
    let (pane, _) = step(
        pane(),
        Event::Passing(ToastLine::first_line("done").unwrap()),
        at(0),
    );
    assert_eq!(rendered(&pane), "done");
    let (pane, effects) = step(pane, Event::Tick, at(9));
    assert!(effects.is_empty());
    assert_eq!(rendered(&pane), "done");
    let (pane, effects) = step(pane, Event::Tick, at(10));
    assert_eq!(effects, [Effect::Draw]);
    assert_eq!(pane.footer_notice(), None);
    assert!(rendered(&pane).contains("Enter send"));
}

#[test]
fn the_newer_passing_message_wins() {
    let (pane, _) = step(
        pane(),
        Event::Passing(ToastLine::first_line("first").unwrap()),
        at(0),
    );
    let (pane, _) = step(
        pane,
        Event::Passing(ToastLine::first_line("second").unwrap()),
        at(9),
    );
    let (pane, _) = step(pane, Event::Tick, at(10));
    assert_eq!(rendered(&pane), "second");
    let (pane, _) = step(pane, Event::Tick, at(18));
    assert_eq!(rendered(&pane), "second");
    let (pane, _) = step(pane, Event::Tick, at(19));
    assert_eq!(pane.footer_notice(), None);
}

#[test]
fn a_question_hint_wins_over_a_passing_message() {
    let (pane, _) = step(pane(), Event::Asked(QuestionKind::YesNo), at(0));
    let (pane, _) = step(
        pane,
        Event::Passing(ToastLine::first_line("done").unwrap()),
        at(1),
    );
    assert_eq!(
        rendered(&pane),
        "answer pending: y/n (? shows the question)"
    );
    let (pane, _) = step(pane, Event::Answered, at(2));
    assert_eq!(rendered(&pane), "done");
}

#[test]
fn escape_on_an_empty_draft_dismisses_the_passing_message() {
    let (pane, _) = feed(pane(), [changed("done")]);
    let (pane, effects) = step(pane, Event::Key(PaneKey::DismissPassing), at(0));
    assert_eq!(pane.footer_notice(), None);
    assert_eq!(effects, [Effect::Draw]);
    let (_, effects) = step(pane, Event::Key(PaneKey::DismissPassing), at(0));
    assert!(effects.is_empty());
}

#[test]
fn a_passing_message_is_recut_after_a_resize() {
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
    assert_eq!(rendered(&pane), "GUZ-2169");
}

#[test]
fn a_hold_command_result_shows_in_the_suffix() {
    let (pane, effects) = feed(pane(), [Event::Kept("hold: on".into())]);
    assert_eq!(effects, [Effect::Draw]);
    assert_eq!(rendered(&pane), "hold: on");
    assert_eq!(pane.kept.iter().collect::<Vec<_>>(), ["hold: on"]);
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
        Event::Kept("report".into()),
        Event::TurnStarted,
        Event::TurnEnded,
        Event::OpenEditor,
        Event::EditorClosed(Some(draft("edited"))),
        Event::Command(Box::new(route("/hold"))),
        changed("message"),
    ]
}

fn walk(pane: &Pane, left: usize, events: &[Event]) {
    if left == 0 {
        return;
    }
    for event in events {
        let (next, effects) = step(pane.clone(), event.clone(), at(0));
        let expected = match event {
            Event::Passing(line) => Some(line.as_str()),
            Event::Kept(text) => Some(text.as_str()),
            _ => pane.footer_notice(),
        };
        assert_eq!(next.footer_notice(), expected, "{event:?}");
        if let Event::Kept(text) = event {
            assert_eq!(next.kept.iter().last(), Some(text.as_str()), "{event:?}");
        }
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
fn every_event_order_keeps_the_passing_message_and_effects_in_step() {
    walk(&pane(), 5, &every_event());
}

#[test]
fn a_kept_notice_leaves_a_count_after_its_message_expires() {
    let (pane, _) = step(pane(), Event::Kept("worker done\nmore".into()), at(0));
    assert_eq!(rendered(&pane), "worker done · Ctrl+T");
    let (pane, _) = step(pane, Event::Tick, at(9));
    assert_eq!(rendered(&pane), "worker done · Ctrl+T");
    let (pane, _) = step(pane, Event::Tick, at(10));
    assert_eq!(rendered(&pane), "1 notice · Ctrl+T reads");
    assert_eq!(pane.kept.iter().collect::<Vec<_>>(), ["worker done\nmore"]);
}

#[test]
fn a_long_kept_preview_reserves_room_for_the_reader_hint() {
    let (pane, _) = feed(
        pane(),
        [
            Event::Kept("abcdefghijklmnop\nmore".into()),
            Event::Resized(Size {
                columns: 16,
                rows: 24,
            }),
        ],
    );
    assert_eq!(rendered(&pane), "abcdefg · Ctrl+T");
    assert_eq!(
        pane.kept.iter().collect::<Vec<_>>(),
        ["abcdefghijklmnop\nmore"]
    );
}

#[test]
fn escape_marks_kept_notices_read_without_losing_them() {
    let (pane, _) = feed(
        pane(),
        [Event::Kept("first".into()), Event::Kept("second".into())],
    );
    let (pane, _) = step(pane, Event::Tick, at(10));
    assert_eq!(rendered(&pane), "2 notices · Ctrl+T reads");
    let (pane, _) = step(pane, Event::Key(PaneKey::DismissPassing), at(11));
    assert!(rendered(&pane).contains("Enter send"));
    assert_eq!(pane.kept.iter().collect::<Vec<_>>(), ["first", "second"]);
}

#[test]
fn a_passing_line_shows_in_the_suffix_and_is_not_kept() {
    let (pane, _) = feed(pane(), [changed("hold: on")]);
    assert_eq!(pane.footer_notice(), Some("hold: on"));
    assert_eq!(pane.kept.iter().count(), 0);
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
        report_hold(HoldFilter::Source("W1".into()), at(0)),
        Event::HeldWorkers(vec![held_worker()]),
        Event::HeldWorkers(vec![]),
        Event::HoldEnded,
        Event::Asked(QuestionKind::YesNo),
        Event::TurnStarted,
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
            Event::HoldStarted(ref wait) if pane.activity == Activity::Idle => {
                assert_eq!(
                    next.held_workers.as_ref().map(|held| &held.wait),
                    Some(wait)
                );
                assert!(next
                    .held_workers
                    .as_ref()
                    .is_some_and(|held| held.workers.is_empty()));
            }
            Event::HeldWorkers(ref workers) if pane.activity == Activity::Holding => {
                let Some(held) = next.held_workers.as_ref() else {
                    panic!("expected held workers");
                };
                assert_eq!(&held.workers, workers);
                assert_eq!(
                    Some(&held.wait),
                    pane.held_workers.as_ref().map(|held| &held.wait)
                );
            }
            Event::HeldWorkers(_) => assert_eq!(next.held_workers, pane.held_workers),
            Event::HoldEnded | Event::Asked(_) | Event::TurnStarted => {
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
