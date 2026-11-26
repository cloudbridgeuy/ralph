use super::*;
use crate::chat_hold::hold_targets;
use crate::chat_nudge::{resolve_nudge, NudgeCommand};
use crate::chat_status::{
    present_ids, route_input, worker_states, EmptySubmit, Listed, Route, WorkerActivity,
    WorkerState,
};
use crate::worker::HarnessId;
use crate::workers_view::RowState;
use std::collections::{BTreeSet, HashMap, HashSet};

fn route(line: &str) -> Route {
    route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new())
}

fn direct(id: &str, text: &str) -> Direct {
    Direct {
        id: id.to_string(),
        text: text.to_string(),
    }
}

fn workers(ids: &[&str]) -> Vec<WorkerState> {
    ids.iter()
        .map(|id| WorkerState {
            id: id.to_string(),
            state: RowState::Live(WorkerActivity::Running),
        })
        .collect()
}

fn status() -> Status {
    Status {
        workers: workers(&["GUZ-2", "GUZ-1", "w1"]),
        ..Status::default()
    }
}

fn values(line: &str) -> Vec<String> {
    direct_completions(line, line.len(), &status())
        .map(|completion| completion.values)
        .unwrap_or_default()
}

#[test]
fn parses_leading_id_and_text() {
    assert_eq!(
        route("@GUZ-1 run tests"),
        Route::Direct(direct("GUZ-1", "run tests"))
    );
    assert_eq!(
        route("  @GUZ-1   hi  "),
        Route::Direct(direct("GUZ-1", "hi"))
    );
    assert_eq!(route("@GUZ-1"), Route::Direct(direct("GUZ-1", "")));
}

#[test]
fn keeps_multiline_text_verbatim() {
    assert_eq!(
        route("@w1 first\n  second\n\nthird"),
        Route::Direct(direct("w1", "first\n  second\n\nthird"))
    );
    assert_eq!(route("@w1\nline"), Route::Direct(direct("w1", "line")));
}

#[test]
fn mid_line_at_and_email_route_to_send() {
    for line in ["hello @GUZ-1 there", "me@example.com", "email me@x.io now"] {
        assert_eq!(route(line), Route::Send(line.to_string()));
    }
}

#[test]
fn double_at_sends_to_model_minus_one_at() {
    assert_eq!(route("@@GUZ-1 hi"), Route::Send("@GUZ-1 hi".to_string()));
    assert_eq!(route("@@@x"), Route::Send("@@x".to_string()));
}

#[test]
fn bare_at_routes_to_send() {
    assert_eq!(route("@"), Route::Send("@".to_string()));
    assert_eq!(route("@ text"), Route::Send("@ text".to_string()));
}

#[test]
fn empty_text_is_refused() {
    let refusal = resolve_direct(direct("w1", ""), &workers(&["w1"]), |_| false).unwrap_err();
    assert!(refusal.starts_with("@w1: "), "{refusal}");
    assert!(refusal.contains("text"), "{refusal}");
}

#[test]
fn thread_report_id_is_refused() {
    let refusal =
        resolve_direct(direct("thread:x", "hi"), &workers(&["thread:x"]), |_| false).unwrap_err();
    assert!(refusal.starts_with("@thread:x: "), "{refusal}");
    assert!(refusal.contains("digest"), "{refusal}");
}

#[test]
fn unknown_id_lists_known_ids() {
    let refusal =
        resolve_direct(direct("nope", "hi"), &workers(&["b", "a"]), |_| false).unwrap_err();
    assert!(refusal.starts_with("@nope: "), "{refusal}");
    assert!(refusal.contains("a, b"), "{refusal}");
    assert!(refusal.contains("@@"), "{refusal}");
    let none = resolve_direct(direct("nope", "hi"), &[], |_| false).unwrap_err();
    assert!(none.contains("no workers"), "{none}");
}

#[test]
fn blocked_worker_is_refused() {
    let refusal =
        resolve_direct(direct("w1", "hi"), &workers(&["w1"]), |id| id == "w1").unwrap_err();
    assert!(refusal.starts_with("@w1: "), "{refusal}");
    assert!(refusal.contains("permission"), "{refusal}");
    assert_eq!(
        resolve_direct(direct("w1", "hi"), &workers(&["w1"]), |_| false),
        Ok(direct("w1", "hi"))
    );
}

#[test]
fn completes_ids_after_at() {
    assert_eq!(values("@"), ["GUZ-1", "GUZ-2", "w1"]);
    assert_eq!(values("@GUZ"), ["GUZ-1", "GUZ-2"]);
    assert!(values("@GUZ-1 ").is_empty());
    assert!(values("@@GUZ").is_empty());
    assert!(values("hi @GUZ").is_empty());
    let completion = direct_completions("@GU", 3, &status()).unwrap();
    assert_eq!(completion.span, 1..3);
}

#[test]
fn a_gone_worker_is_not_completed_after_at() {
    let mut status = status();
    status.workers[0].state = RowState::Gone;
    let completion = direct_completions("@", 1, &status).unwrap();
    assert_eq!(completion.values, ["GUZ-1", "w1"]);
    let refusal = resolve_direct(direct("nope", "hi"), &status.workers, |_| false).unwrap_err();
    assert!(refusal.contains("running: GUZ-1, w1;"), "{refusal}");
    assert_eq!(
        resolve_direct(direct("GUZ-2", "hi"), &status.workers, |_| false),
        Ok(direct("GUZ-2", "hi"))
    );
}

#[test]
fn direct_route_waits_for_turn_end() {
    assert!(!Route::Direct(direct("w1", "hi")).runs_mid_turn());
}

#[test]
fn memory_line_shows_text_and_result() {
    assert_eq!(
        memory_line(&direct("w1", "a\nb"), "Sent to worker w1; busy."),
        "@w1 a\nb\nResult: Sent to worker w1; busy."
    );
}

#[test]
fn an_unparsed_entry_is_listed_but_takes_no_action() {
    let listed = [Listed::headless("bad_id", HarnessId::Claude)];
    let none = HashSet::new();
    let status = Status {
        workers: worker_states(&listed, &HashMap::new(), &none, None, &none),
        ..Status::default()
    };
    assert_eq!(present_ids(&status.workers), ["bad_id"]);
    assert!(hold_targets(&status).is_empty());
    assert!(resolve_direct(direct("bad_id", "hi"), &status.workers, |_| false).is_err());
    assert!(resolve_nudge(NudgeCommand::Bare, &status.workers, |_| false).is_err());
    assert!(direct_completions("@", 1, &status).is_none_or(|found| found.values.is_empty()));
}
