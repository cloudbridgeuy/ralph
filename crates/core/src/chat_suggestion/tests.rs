use super::*;
use crate::chat_send_it::{run_end_prefill, Next as SendItNext, StopReason};
use crate::chat_status::{ScheduleState, WatchState, WorkerActivity, WorkerState};
use crate::inbox::{ArrivalName, Entry, InboxId};
use crate::worker::{Report, ReportKind, ReportStatus};
use crate::workers_view::RowState;
use serde_json::json;
use std::path::Path;

fn parse(text: &str) -> Result<String, String> {
    checked(text)
}

#[test]
fn plain_text_is_kept_and_trimmed() {
    assert_eq!(parse("  yes, go ahead \n"), Ok("yes, go ahead".to_string()));
}

#[test]
fn empty_and_whitespace_are_rejected() {
    assert!(parse("").is_err());
    assert!(parse(" \t \n ").is_err());
}

#[test]
fn inner_line_breaks_are_rejected() {
    assert!(parse("one\ntwo").unwrap_err().contains("line break"));
    assert!(parse("one\rtwo").unwrap_err().contains("line break"));
}

#[test]
fn unicode_separators_and_control_characters_are_rejected() {
    assert!(parse("one\u{2028}two").is_err());
    assert!(parse("one\u{2029}two").is_err());
    assert!(parse("one\u{0085}two").is_err());
    assert!(parse("one\ttwo").is_err());
}

#[test]
fn length_limit_counts_characters_and_never_truncates() {
    assert_eq!(parse(&"a".repeat(200)).map(|t| t.len()), Ok(200));
    let error = parse(&"a".repeat(201)).unwrap_err();
    assert!(error.contains("201") && error.contains("200"));
    assert_eq!(parse(&"é".repeat(200)).map(|t| t.chars().count()), Ok(200));
    assert!(parse(&"é".repeat(201)).is_err());
}

fn some(text: &str) -> Option<String> {
    Some(text.to_string())
}

fn draft(text: &str) -> Option<Prefill> {
    Some(Prefill::Draft(text.to_string()))
}

fn suggestion(text: &str) -> Option<Prefill> {
    Some(Prefill::Suggestion(text.to_string()))
}

#[test]
fn a_draft_always_wins() {
    assert_eq!(prefill(true, some("d"), some("s")), draft("d"));
    assert_eq!(prefill(false, some("d"), some("s")), draft("d"));
    assert_eq!(prefill(true, some("d"), None), draft("d"));
    assert_eq!(prefill(false, some("d"), None), draft("d"));
}

#[test]
fn a_suggestion_fills_only_after_a_reply_without_a_draft() {
    assert_eq!(prefill(true, None, some("s")), suggestion("s"));
    assert_eq!(prefill(false, None, some("s")), None);
}

#[test]
fn a_driven_line_fills_an_empty_buffer_only() {
    assert_eq!(
        driven_fill("", Some("/send-it go")),
        Some("/send-it go".to_string())
    );
    assert_eq!(driven_fill("my draft", Some("/send-it go")), None);
    assert_eq!(driven_fill("", None), None);
}

fn after_a_turn_without_a_reply(stop: StopReason) -> Next {
    turn_end(TurnEnd {
        auto_hold: true,
        replied: false,
        draft: None,
        suggestion: run_end_prefill(&SendItNext::Stop(stop)).map(Suggestion::Open),
        status: &Status::default(),
    })
}

#[test]
fn a_no_reply_stop_still_prefills_send_it_go() {
    assert_eq!(
        after_a_turn_without_a_reply(StopReason::NoReply),
        fill("/send-it go")
    );
}

#[test]
fn a_check_that_cannot_start_prefills_send_it_go() {
    let stop = StopReason::CheckNotStarted {
        step: 1,
        error: "boom".to_string(),
    };
    assert_eq!(after_a_turn_without_a_reply(stop), fill("/send-it go"));
}

#[test]
fn a_take_over_after_a_no_reply_turn_fills_nothing() {
    assert_eq!(
        after_a_turn_without_a_reply(StopReason::TookOver),
        Next::Nothing
    );
}

#[test]
fn nothing_in_nothing_out() {
    assert_eq!(prefill(true, None, None), None);
    assert_eq!(prefill(false, None, None), None);
}

#[test]
fn untouched_needs_exact_equality() {
    assert!(untouched("yes", "yes"));
    assert!(untouched("", ""));
    assert!(!untouched("yes", "ye"));
    assert!(!untouched("yes", "yes "));
    assert!(!untouched("yes", "Yes"));
    assert!(!untouched("yes", ""));
}

#[test]
fn identical_send_is_accepted() {
    assert_eq!(outcome("yes", "yes"), Outcome::Accepted);
}

#[test]
fn longer_send_with_the_suggestion_as_prefix_is_extended() {
    assert_eq!(outcome("yes", "yes, and more"), Outcome::Extended);
}

#[test]
fn replaced_text_is_discarded() {
    assert_eq!(outcome("yes", "no way"), Outcome::Discarded);
}

#[test]
fn surrounding_whitespace_is_trimmed_before_comparing() {
    assert_eq!(outcome("yes", "  yes \n"), Outcome::Accepted);
    assert_eq!(outcome("yes", " yes please "), Outcome::Extended);
}

#[test]
fn empty_send_is_discarded() {
    assert_eq!(outcome("yes", ""), Outcome::Discarded);
    assert_eq!(outcome("yes", "   "), Outcome::Discarded);
}

#[test]
fn case_only_change_is_discarded() {
    assert_eq!(outcome("yes", "Yes"), Outcome::Discarded);
}

#[test]
fn accepted_command_counts_as_accepted() {
    assert_eq!(outcome("/help", "/help"), Outcome::Accepted);
}

#[test]
fn shorter_prefix_of_the_suggestion_is_discarded() {
    assert_eq!(outcome("yes please", "yes"), Outcome::Discarded);
}

#[test]
fn record_trims_sent_and_serializes_exact_keys() {
    let record = SuggestionRecord::new(
        "2026-01-01T00:00:00+00:00".to_string(),
        "7-t",
        7,
        "yes",
        " yes ok ",
    );
    assert_eq!(
        serde_json::to_value(&record).unwrap(),
        json!({
            "ts": "2026-01-01T00:00:00+00:00",
            "run": "7-t",
            "turn": 7,
            "outcome": "extended",
            "suggestion": "yes",
            "sent": "yes ok"
        })
    );
    assert_eq!(
        serde_json::to_string(&record).unwrap(),
        r#"{"ts":"2026-01-01T00:00:00+00:00","run":"7-t","turn":7,"outcome":"extended","suggestion":"yes","sent":"yes ok"}"#
    );
}

fn running(id: &str) -> WorkerState {
    WorkerState {
        id: id.to_string(),
        state: RowState::Live(WorkerActivity::Running),
    }
}

fn status() -> Status {
    Status {
        workers: vec![
            running("GUZ-1"),
            WorkerState {
                id: "GUZ-9".to_string(),
                state: RowState::Live(WorkerActivity::Reported(ReportKind::Worker(
                    ReportStatus::Done,
                ))),
            },
            WorkerState {
                id: "GUZ-5".to_string(),
                state: RowState::Live(WorkerActivity::Idle),
            },
        ],
        watches: vec![WatchState {
            id: "watch:ci".to_string(),
            left: None,
        }],
        schedule: vec![ScheduleState {
            id: "nightly".to_string(),
            time: "09:00".to_string(),
        }],
        ..Status::default()
    }
}

fn end(suggestion: &str) -> Next {
    end_with(true, true, None, suggestion)
}

fn end_with(auto_hold: bool, replied: bool, draft: Option<&str>, suggestion: &str) -> Next {
    turn_end(TurnEnd {
        auto_hold,
        replied,
        draft: draft.map(str::to_string),
        suggestion: Some(Suggestion::Open(suggestion.to_string())),
        status: &status(),
    })
}

fn hold(target: &str) -> Next {
    Next::Hold(HoldFilter::Source(target.to_string()))
}

fn fill(text: &str) -> Next {
    Next::Prefill(Prefill::Suggestion(text.to_string()))
}

#[test]
fn a_running_worker_target_holds() {
    assert_eq!(end("/hold GUZ-1"), hold("GUZ-1"));
}

#[test]
fn a_done_worker_target_holds() {
    assert_eq!(end("/hold GUZ-9"), hold("GUZ-9"));
}

#[test]
fn an_idle_worker_target_holds() {
    assert_eq!(end("/hold GUZ-5"), hold("GUZ-5"));
}

#[test]
fn a_watch_target_holds() {
    assert_eq!(end("/hold watch:ci"), hold("watch:ci"));
}

#[test]
fn a_schedule_target_holds_and_matches_the_task_reports() {
    assert_eq!(end("/hold schedule:nightly"), hold("schedule:nightly"));
    let Next::Hold(filter) = end("/hold schedule:nightly") else {
        panic!("expected a hold");
    };
    for worker in ["schedule:nightly", "sched-nightly"] {
        let entry = Entry {
            id: InboxId::FIRST,
            source: ArrivalName::from_path(Path::new("s")).unwrap(),
            report: Report {
                from: crate::worker::Sender::parse(worker).unwrap(),
                at: chrono::DateTime::UNIX_EPOCH,
                status: crate::worker::ReportKind::Worker(ReportStatus::Done),
                text: String::new(),
            },
        };
        assert!(filter.matches(&entry));
    }
    assert_eq!(end("/hold nightly"), fill("/hold nightly"));
}

#[test]
fn an_unknown_target_prefills() {
    assert_eq!(end("/hold nobody"), fill("/hold nobody"));
}

fn set(targets: &[&str]) -> Next {
    Next::Hold(HoldFilter::Set(
        targets.iter().map(|target| target.to_string()).collect(),
    ))
}

#[test]
fn a_bare_hold_holds_for_anyone_when_there_are_targets() {
    assert_eq!(end("/hold"), Next::Hold(HoldFilter::Any));
}

#[test]
fn a_bare_hold_prefills_without_targets() {
    let next = turn_end(TurnEnd {
        auto_hold: true,
        replied: true,
        draft: None,
        suggestion: Some(Suggestion::Open("/hold".to_string())),
        status: &Status::default(),
    });
    assert_eq!(next, fill("/hold"));
}

#[test]
fn a_gone_worker_target_prefills() {
    let mut status = status();
    status.workers[0].state = RowState::Gone;
    let next = turn_end(TurnEnd {
        auto_hold: true,
        replied: true,
        draft: None,
        suggestion: Some(Suggestion::Open("/hold GUZ-1".to_string())),
        status: &status,
    });
    assert_eq!(next, fill("/hold GUZ-1"));
}

#[test]
fn listed_targets_hold_as_a_set_in_the_order_given() {
    assert_eq!(end("/hold GUZ-1 watch:ci"), set(&["GUZ-1", "watch:ci"]));
    assert_eq!(
        end("/hold schedule:nightly GUZ-9 GUZ-1"),
        set(&["schedule:nightly", "GUZ-9", "GUZ-1"])
    );
}

#[test]
fn one_unknown_target_prefills() {
    assert_eq!(end("/hold GUZ-1 nobody"), fill("/hold GUZ-1 nobody"));
    assert_eq!(end("/hold nobody GUZ-1"), fill("/hold nobody GUZ-1"));
}

#[test]
fn non_canonical_spacing_case_or_duplicates_prefill() {
    for text in [
        "/hold ",
        "/hold  GUZ-1",
        "/hold GUZ-1 ",
        " /hold GUZ-1",
        "/hold\tGUZ-1",
        "/hold GUZ-1  watch:ci",
        "/hold GUZ-1\twatch:ci",
        "/hold GUZ-1 GUZ-1",
        "/hold GUZ-1 watch:ci GUZ-1",
        "/hold guz-1",
        "/holdGUZ-1",
        "/hold\n",
    ] {
        assert_eq!(end(text), fill(text), "{text:?}");
    }
}

#[test]
fn auto_hold_off_prefills() {
    for text in ["/hold GUZ-1", "/hold", "/hold GUZ-1 watch:ci"] {
        assert_eq!(end_with(false, true, None, text), fill(text));
    }
}

#[test]
fn without_a_reply_nothing_happens() {
    assert_eq!(end_with(true, false, None, "/hold GUZ-1"), Next::Nothing);
}

#[test]
fn a_draft_beats_a_hold() {
    assert_eq!(
        end_with(true, true, Some("d"), "/hold GUZ-1"),
        Next::Prefill(Prefill::Draft("d".to_string()))
    );
}

#[test]
fn a_plain_suggestion_prefills() {
    assert_eq!(end("yes"), fill("yes"));
}

#[test]
fn no_suggestion_means_nothing() {
    let next = turn_end(TurnEnd {
        auto_hold: true,
        replied: true,
        draft: None,
        suggestion: None,
        status: &status(),
    });
    assert_eq!(next, Next::Nothing);
}

#[test]
fn the_held_outcome_serializes_as_held() {
    assert_eq!(serde_json::to_value(Outcome::Held).unwrap(), json!("held"));
    assert_eq!(serde_json::to_string(&Outcome::Held).unwrap(), "\"held\"");
}

#[test]
fn a_held_record_has_the_held_outcome_and_the_suggestion_as_sent() {
    let record = SuggestionRecord::held(
        "2026-01-01T00:00:00+00:00".to_string(),
        "7-t",
        7,
        "/hold GUZ-1",
    );
    assert_eq!(
        serde_json::to_value(&record).unwrap(),
        json!({
            "ts": "2026-01-01T00:00:00+00:00",
            "run": "7-t",
            "turn": 7,
            "outcome": "held",
            "suggestion": "/hold GUZ-1",
            "sent": "/hold GUZ-1"
        })
    );
}

#[test]
fn the_notice_names_the_target_and_the_way_out() {
    assert_eq!(
        auto_hold_notice(&HoldFilter::Source("GUZ-1".to_string())),
        "auto-hold: GUZ-1 · Ctrl-Q to type"
    );
}

#[test]
fn the_notice_names_a_set_or_anyone() {
    assert_eq!(
        auto_hold_notice(&HoldFilter::Set(vec!["a".to_string(), "b".to_string()])),
        "auto-hold: a, b · Ctrl-Q to type"
    );
    assert_eq!(
        auto_hold_notice(&HoldFilter::Any),
        "auto-hold: anyone · Ctrl-Q to type"
    );
}

#[test]
fn from_reply_takes_the_last_next_step_line() {
    assert_eq!(from_reply("a\nNext step: run it"), some("run it"));
    assert_eq!(
        from_reply("Next step: first\nmore\nNext step: second"),
        some("second")
    );
    assert_eq!(
        from_reply("Next step: go\n\nThanks for reading."),
        some("go")
    );
}

#[test]
fn from_reply_accepts_next_and_markup() {
    assert_eq!(from_reply("Next: run it"), some("run it"));
    assert_eq!(from_reply("**Next step:** run it"), some("run it"));
    assert_eq!(from_reply("- next step: run it"), some("run it"));
}

#[test]
fn from_reply_strips_one_outer_pair_of_quotes_or_backticks() {
    assert_eq!(from_reply("Next step: \"run it\""), some("run it"));
    assert_eq!(from_reply("Next step: `run it`"), some("run it"));
    assert_eq!(from_reply("Next step: \"\"run it\"\""), some("\"run it\""));
    assert_eq!(from_reply("Next step: \"run it"), some("\"run it"));
    assert_eq!(
        from_reply("Next step: say \"yes\" now"),
        some("say \"yes\" now")
    );
}

#[test]
fn from_reply_is_none_without_a_usable_line() {
    assert_eq!(from_reply("Nothing to do."), None);
    assert_eq!(from_reply(""), None);
    assert_eq!(from_reply("Next step:"), None);
    assert_eq!(from_reply("Next step: \"\""), None);
    assert_eq!(from_reply("Next step: ``"), None);
    assert_eq!(from_reply("The next steps are unclear"), None);
}

#[test]
fn from_reply_never_truncates_and_never_errors() {
    let fits = "a".repeat(SUGGESTION_MAX_CHARS);
    let long = "a".repeat(SUGGESTION_MAX_CHARS + 1);
    assert_eq!(from_reply(&format!("Next step: {fits}")), Some(fits));
    assert_eq!(from_reply(&format!("Next step: {long}")), None);
    assert_eq!(
        from_reply(&format!("Next step: \"{}\"", "é".repeat(200))),
        Some("é".repeat(200))
    );
}

#[test]
fn from_reply_drops_text_with_control_characters() {
    assert_eq!(from_reply("Next step: a\tb"), None);
    assert_eq!(from_reply("Next step: a\u{2028}b"), None);
}

#[test]
fn a_hold_in_the_next_step_line_keeps_the_exact_hold_text() {
    assert_eq!(from_reply("Next step: `/hold`"), some("/hold"));
    assert_eq!(
        from_reply("Next step: /hold worker-a"),
        some("/hold worker-a")
    );
}

#[test]
fn a_run_end_line_is_filled_after_a_turn_with_no_reply() {
    assert_eq!(
        end_with(true, false, None, "/send-it go"),
        fill("/send-it go")
    );
    assert_eq!(
        end_with(true, false, None, "/send-it status"),
        fill("/send-it status")
    );
}

#[test]
fn a_typed_draft_wins_over_a_run_end_line() {
    assert_eq!(
        end_with(true, false, Some("mine"), "/send-it go"),
        Next::Prefill(Prefill::Draft("mine".to_string()))
    );
}

#[test]
fn other_suggestions_stay_hidden_after_a_turn_with_no_reply() {
    assert_eq!(end_with(true, false, None, "run the tests"), Next::Nothing);
}

#[test]
fn a_gap_keeps_the_suggestion_and_the_prefill_never_holds() {
    use crate::chat_stage::{suggestion_after, Gap};
    let gap = Gap {
        unnamed: vec!["s1".to_string()],
    };
    let after = |gap: Option<&Gap>| {
        turn_end(TurnEnd {
            auto_hold: true,
            replied: true,
            draft: None,
            suggestion: suggestion_after(some("/hold"), gap),
            status: &status(),
        })
    };
    assert_eq!(after(Some(&gap)), fill("/hold"));
    assert_eq!(after(None), Next::Hold(HoldFilter::Any));
}
