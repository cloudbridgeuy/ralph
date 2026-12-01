use super::*;
use crate::chat_status::{ScheduleState, Status, WatchState, WorkerActivity, WorkerState};
use crate::inbox::{Arrival, ArrivalName, InboxId, Ledger};
use crate::worker::{Report, ReportKind, ReportStatus};
use crate::workers_view::RowState;
use std::path::Path;

fn file_name(worker: &str) -> String {
    format!("20261025122100-000003-{worker}.json")
}

fn arrival_name(worker: &str) -> ArrivalName {
    ArrivalName::from_path(Path::new(&file_name(worker))).unwrap()
}

fn entry(worker: &str) -> Entry {
    Entry {
        id: InboxId::FIRST,
        source: arrival_name(worker),
        report: Report {
            from: crate::worker::Sender::parse(worker).unwrap(),
            at: chrono::DateTime::UNIX_EPOCH,
            status: ReportKind::Worker(ReportStatus::Done),
            text: String::new(),
        },
    }
}

fn close_entry(thread: &str) -> Entry {
    let worker = format!("thread:{thread}");
    Entry {
        id: InboxId::FIRST,
        source: arrival_name(&worker),
        report: Report::thread_closed(
            &crate::chat_thread::ThreadName::parse(thread).unwrap(),
            chrono::DateTime::UNIX_EPOCH,
            String::new(),
        ),
    }
}

fn queued<const N: usize>(entries: [Entry; N]) -> Vec<Entry> {
    let mut ledger = Ledger::default();
    ledger.ingest(entries.into_iter().enumerate().map(|(n, entry)| Arrival {
        name: arrival_name(&n.to_string()),
        report: entry.report,
    }));
    ledger.entries().to_vec()
}

fn source(name: &str) -> HoldFilter {
    HoldFilter::Source(name.to_string())
}

#[test]
fn parse_without_args_is_any() {
    assert_eq!(HoldFilter::parse(""), Some(HoldFilter::Any));
    assert_eq!(HoldFilter::parse("  "), Some(HoldFilter::Any));
}

#[test]
fn parse_one_token_is_a_source() {
    assert_eq!(HoldFilter::parse(" w1 "), Some(source("w1")));
    assert_eq!(HoldFilter::parse("watch:ci"), Some(source("watch:ci")));
}

fn set(names: &[&str]) -> HoldFilter {
    HoldFilter::Set(names.iter().map(|name| name.to_string()).collect())
}

#[test]
fn parse_several_tokens_is_a_set_in_typed_order() {
    assert_eq!(HoldFilter::parse("b a"), Some(set(&["b", "a"])));
    assert_eq!(
        HoldFilter::parse("  a \t b  c "),
        Some(set(&["a", "b", "c"]))
    );
}

#[test]
fn parse_drops_duplicates_and_collapses_to_a_source() {
    assert_eq!(HoldFilter::parse("a b a"), Some(set(&["a", "b"])));
    assert_eq!(HoldFilter::parse("a a"), Some(source("a")));
}

#[test]
fn render_is_the_canonical_command() {
    assert_eq!(HoldFilter::Any.render(), "/hold");
    assert_eq!(source("a").render(), "/hold a");
    assert_eq!(set(&["a", "b"]).render(), "/hold a b");
}

#[test]
fn label_joins_a_set() {
    assert_eq!(set(&["a", "b"]).label(), "a, b");
}

#[test]
fn bar_variants_shrink_to_the_label_or_the_member_count() {
    assert_eq!(HoldFilter::Any.bar_variants(), ["from anyone", "anyone"]);
    assert_eq!(source("a").bar_variants(), ["from a", "a"]);
    assert_eq!(set(&["a", "b"]).bar_variants(), ["from a, b", "from 2"]);
}

#[test]
fn a_set_matches_any_member() {
    assert!(set(&["a", "b"]).matches(&entry("b")));
    assert!(!set(&["a", "b"]).matches(&entry("c")));
}

#[test]
fn a_schedule_member_of_a_set_matches_its_worker() {
    assert!(set(&["a", "schedule:x"]).matches(&entry("sched-x")));
}

#[test]
fn first_match_hits_any_member_of_a_set() {
    let entries = queued([entry("c"), entry("b"), entry("a")]);
    let found = first_match(&entries, &set(&["a", "b"]));
    assert_eq!(found, Some(entries[1].id));
}

#[test]
fn label_names_the_source_or_any() {
    assert_eq!(HoldFilter::Any.label(), "anyone");
    assert_eq!(source("watch:ci").label(), "watch:ci");
}

#[test]
fn any_matches_every_entry() {
    assert!(HoldFilter::Any.matches(&entry("w1")));
}

#[test]
fn source_matches_exactly() {
    assert!(source("w1").matches(&entry("w1")));
    assert!(!source("w1").matches(&entry("w10")));
    assert!(!source("w1").matches(&entry("W1")));
    assert!(!source("w1").matches(&entry("watch:w1")));
}

#[test]
fn a_schedule_tag_matches_its_scheduled_worker_too() {
    assert!(source("schedule:a").matches(&entry("schedule:a")));
    assert!(source("schedule:a").matches(&entry("sched-a")));
    assert!(!source("schedule:a").matches(&entry("sched-ab")));
    assert!(!source("sched-a").matches(&entry("schedule:a")));
}

#[test]
fn source_matches_the_worker_not_the_file_name() {
    let held = entry("w2");
    assert!(source("w2").matches(&held));
    assert!(!source(&file_name("w2")).matches(&held));
}

#[test]
fn first_match_is_none_without_entries() {
    assert_eq!(first_match(&[], &HoldFilter::Any), None);
}

#[test]
fn first_match_any_is_the_first_entry() {
    let entries = queued([entry("a"), entry("b")]);
    assert_eq!(first_match(&entries, &HoldFilter::Any), Some(entries[0].id));
}

#[test]
fn first_match_skips_other_sources_and_takes_the_earliest() {
    let entries = queued([entry("a"), entry("b"), entry("b")]);
    let found = first_match(&entries, &source("b"));
    assert_eq!(found, Some(entries[1].id));
}

#[test]
fn first_match_is_none_when_no_source_matches() {
    assert_eq!(first_match(&[entry("a")], &source("b")), None);
}

#[test]
fn ctrl_q_and_ctrl_d_leave() {
    assert_eq!(hold_key(&[0x11]), Some(Leave));
    assert_eq!(hold_key(&[0x04]), Some(Leave));
}

#[test]
fn leave_key_is_found_among_other_bytes() {
    assert_eq!(hold_key(b"ab\x11"), Some(Leave));
}

#[test]
fn other_keys_do_not_leave() {
    assert_eq!(hold_key(b""), None);
    assert_eq!(hold_key(b"q"), None);
    assert_eq!(hold_key(&[0x03, 0x1b, b'\r']), None);
}

#[test]
fn redraw_returns_to_the_line_start_and_drops_the_newline() {
    assert_eq!(redraw("bar\n", 0, 80), "\r\x1b[Jbar");
    assert_eq!(redraw("bar", 80, 80), "\r\x1b[Jbar");
}

#[test]
fn redraw_climbs_over_the_rows_a_narrower_terminal_wrapped_the_old_bar_onto() {
    assert_eq!(redraw("bar", 120, 50), "\r\x1b[2A\x1b[Jbar");
    assert_eq!(redraw("bar", 50, 120), "\r\x1b[Jbar");
}

fn status(workers: &[&str], watches: &[&str], schedule: &[&str]) -> Status {
    Status {
        workers: workers
            .iter()
            .map(|id| WorkerState {
                id: id.to_string(),
                state: RowState::Live(WorkerActivity::Running),
            })
            .collect(),
        watches: watches
            .iter()
            .map(|id| WatchState {
                id: id.to_string(),
                left: None,
            })
            .collect(),
        schedule: schedule
            .iter()
            .map(|id| ScheduleState {
                id: id.to_string(),
                time: "09:00".to_string(),
            })
            .collect(),
        ..Status::default()
    }
}

fn complete(line: &str, status: &Status) -> Option<HoldCompletion> {
    hold_completions(line, line.len(), status)
}

fn values(line: &str, status: &Status) -> Vec<String> {
    complete(line, status).map(|c| c.values).unwrap_or_default()
}

#[test]
fn completion_offers_every_kind_sorted() {
    let status = status(&["GUZ-2", "GUZ-1"], &["watch:ci"], &["nightly"]);
    assert_eq!(
        complete("/hold ", &status),
        Some(HoldCompletion {
            span: 6..6,
            values: vec![
                "GUZ-1".to_string(),
                "GUZ-2".to_string(),
                "schedule:nightly".to_string(),
                "watch:ci".to_string(),
            ],
        })
    );
}

#[test]
fn completion_filters_by_the_partial_word() {
    let status = status(&["GUZ-1", "w1"], &["watch:ci", "watch:docs"], &["nightly"]);
    let completion = complete("/hold watch:c", &status).unwrap();
    assert_eq!(completion.span, 6..13);
    assert_eq!(completion.values, ["watch:ci"]);
    assert_eq!(values("/hold w", &status), ["w1", "watch:ci", "watch:docs"]);
    assert_eq!(values("/hold sch", &status), ["schedule:nightly"]);
    assert_eq!(values("/hold GUZ", &status), ["GUZ-1"]);
}

#[test]
fn completion_offers_each_kind_alone() {
    assert_eq!(values("/hold ", &status(&["w1"], &[], &[])), ["w1"]);
    assert_eq!(
        values("/hold ", &status(&[], &["watch:ci"], &[])),
        ["watch:ci"]
    );
    assert_eq!(values("/hold ", &status(&[], &[], &["a"])), ["schedule:a"]);
}

#[test]
fn completion_lists_a_running_schedule_once() {
    let status = status(&[], &["schedule:nightly"], &["nightly"]);
    assert_eq!(values("/hold ", &status), ["schedule:nightly"]);
}

#[test]
fn completion_with_nothing_to_offer_is_empty() {
    assert_eq!(
        complete("/hold ", &Status::default()),
        Some(HoldCompletion {
            span: 6..6,
            values: vec![],
        })
    );
    assert_eq!(
        values("/hold zz", &status(&["w1"], &[], &[])),
        Vec::<String>::new()
    );
}

#[test]
fn completion_allows_spaces_around_the_command() {
    let status = status(&["w1"], &[], &[]);
    let completion = complete("  /hold   w", &status).unwrap();
    assert_eq!(completion.span, 10..11);
    assert_eq!(completion.values, ["w1"]);
}

#[test]
fn completion_only_applies_to_the_hold_argument() {
    let status = status(&["w1"], &["watch:ci"], &["a"]);
    for line in [
        "",
        "/hold",
        "/holdw",
        "/workers ",
        "hello /hold ",
        "/inbox ",
    ] {
        assert_eq!(complete(line, &status), None, "{line:?}");
    }
}

#[test]
fn completion_continues_with_the_word_under_the_cursor() {
    let status = status(&["w1", "w2"], &["watch:ci"], &["nightly"]);
    let completion = complete("/hold w1 w", &status).unwrap();
    assert_eq!(completion.span, 9..10);
    assert_eq!(completion.values, ["w2", "watch:ci"]);
    let completion = complete("/hold w1  watch:c", &status).unwrap();
    assert_eq!(completion.span, 10..17);
    assert_eq!(completion.values, ["watch:ci"]);
}

#[test]
fn completion_skips_targets_already_typed() {
    let status = status(&["w1", "w2"], &["watch:ci"], &[]);
    assert_eq!(values("/hold w1 ", &status), ["w2", "watch:ci"]);
    assert_eq!(values("/hold w2 w1 ", &status), ["watch:ci"]);
    assert_eq!(values("/hold w1 w1", &status), Vec::<String>::new());
}

#[test]
fn completion_after_the_last_space_spans_nothing() {
    let completion = complete("/hold w1 ", &status(&["w1", "w2"], &[], &[])).unwrap();
    assert_eq!(completion.span, 9..9);
}

#[test]
fn completion_reads_only_the_text_before_the_cursor() {
    let status = status(&["w1"], &[], &[]);
    let completion = hold_completions("/hold w trailing", 7, &status).unwrap();
    assert_eq!(completion.span, 6..7);
    assert_eq!(completion.values, ["w1"]);
    assert_eq!(hold_completions("/hold w1", 3, &status), None);
}

#[test]
fn completion_ignores_a_cursor_inside_a_character() {
    let status = status(&["w1"], &[], &[]);
    assert_eq!(hold_completions("/hold é", 7, &status), None);
    assert_eq!(hold_completions("/hold w", 99, &status), None);
}

#[test]
fn completion_leaves_out_gone_workers() {
    let mut status = status(&["w1", "w2"], &[], &[]);
    status.workers[0].state = RowState::Gone;
    assert_eq!(values("/hold ", &status), ["w2"]);
}

#[test]
fn targets_are_every_listed_worker_watches_and_schedules() {
    let mut status = status(&["GUZ-1", "GUZ-2", "GUZ-3"], &["watch:ci"], &["nightly"]);
    status.workers[1].state = RowState::Live(WorkerActivity::Reported(ReportKind::Worker(
        ReportStatus::Done,
    )));
    status.workers[2].state = RowState::Gone;
    let targets: Vec<String> = hold_targets(&status).into_iter().collect();
    assert_eq!(
        targets,
        ["GUZ-1", "GUZ-2", "GUZ-3", "schedule:nightly", "watch:ci"]
    );
}

#[test]
fn completion_offers_idle_and_done_workers() {
    let mut status = status(&["w1", "w2"], &[], &[]);
    status.workers[0].state = RowState::Live(WorkerActivity::Idle);
    status.workers[1].state = RowState::Live(WorkerActivity::Reported(ReportKind::Worker(
        ReportStatus::Done,
    )));
    assert_eq!(values("/hold ", &status), ["w1", "w2"]);
}

#[test]
fn first_match_skips_thread_closed_entries() {
    let entries = queued([close_entry("side"), entry("w1")]);
    let found = first_match(&entries, &HoldFilter::Any);
    assert_eq!(found, Some(entries[1].id));
}

#[test]
fn first_match_none_when_only_close_entry() {
    let entries = [close_entry("side")];
    assert_eq!(first_match(&entries, &HoldFilter::Any), None);
    assert_eq!(first_match(&entries, &source("thread:side")), None);
}

fn exited(ids: &[&str]) -> (Status, BTreeSet<WorkerId>) {
    let mut status = status(ids, &[], &[]);
    for worker in &mut status.workers {
        worker.state = RowState::Gone;
    }
    let posted = ids.iter().map(|id| WorkerId::parse(id).unwrap()).collect();
    (status, posted)
}

#[test]
fn a_hold_on_an_exited_worker_with_no_pending_report_ends() {
    let (status, posted) = exited(&["a", "b"]);
    for filter in [source("a"), set(&["a", "b"])] {
        let check = hold_check(&filter, &[entry("c")], &status, &posted);
        assert_eq!(check, HoldCheck::Ended);
    }
}

#[test]
fn an_unlisted_source_keeps_the_hold_open() {
    let (status, posted) = exited(&["a"]);
    for filter in [source("ci"), set(&["a", "ci"]), HoldFilter::Any] {
        assert_eq!(hold_check(&filter, &[], &status, &posted), HoldCheck::Wait);
    }
    let unposted = hold_check(&source("a"), &[], &status, &BTreeSet::new());
    assert_eq!(unposted, HoldCheck::Wait);
}

#[test]
fn a_watch_with_the_exited_worker_id_keeps_the_hold_open() {
    let (mut status, posted) = exited(&["a"]);
    status.watches = self::status(&[], &["a"], &[]).watches;
    assert_eq!(
        hold_check(&source("a"), &[], &status, &posted),
        HoldCheck::Wait
    );
}

#[test]
fn a_listed_schedule_of_the_exited_worker_keeps_the_hold_open() {
    let (mut status, posted) = exited(&["sched-nightly"]);
    status.schedule = self::status(&[], &[], &["nightly"]).schedule;
    let check = hold_check(&source("sched-nightly"), &[], &status, &posted);
    assert_eq!(check, HoldCheck::Wait);
}

#[test]
fn a_pending_report_wins_over_the_exit() {
    let (status, posted) = exited(&["a"]);
    let pending = [entry("a")];
    let check = hold_check(&source("a"), &pending, &status, &posted);
    assert_eq!(check, HoldCheck::Item(InboxId::FIRST));
}

#[test]
fn a_server_notice_matches_a_hold_on_any_of_its_workers() {
    let entry = entry("server:o1,o2");
    assert!(source("o2").matches(&entry));
    assert!(set(&["x", "o1"]).matches(&entry));
    assert!(!source("o3").matches(&entry));
}
