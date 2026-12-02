use super::*;
use crate::chat_hold::{hold_check, HoldCheck, HoldFilter};
use crate::chat_status::Status;
use crate::inbox::{Arrival, ArrivalName, Entry, InboxId, Ledger};
use crate::worker::{ReportKind, ReportStatus, Sender};
use std::collections::BTreeSet;
use std::path::Path;

fn pending(senders: &[&str]) -> Vec<Entry> {
    let mut ledger = Ledger::default();
    ledger.ingest(senders.iter().enumerate().map(|(n, sender)| Arrival {
        name:
            ArrivalName::from_path(Path::new(&format!("20261025122100-00000{n}-w.json"))).unwrap(),
        report: Report {
            from: Sender::parse(sender).unwrap(),
            at: chrono::DateTime::UNIX_EPOCH,
            status: ReportKind::Worker(ReportStatus::Done),
            text: "was stopped".to_string(),
        },
    }));
    ledger.entries().to_vec()
}

fn waits(entries: &[Entry]) -> bool {
    let filter = HoldFilter::Source(check_watch_id(0));
    let check = hold_check(&filter, entries, &Status::default(), &BTreeSet::new());
    check == HoldCheck::Wait
}

fn remaining(entries: &[Entry], discarded: &[InboxId]) -> Vec<Entry> {
    entries
        .iter()
        .filter(|entry| !discarded.contains(&entry.id))
        .cloned()
        .collect()
}

#[test]
fn a_stopped_report_of_the_check_watch_is_selected_for_discard() {
    let entries = pending(&["watch:send-it-1"]);
    assert_eq!(
        reports_from(&entries, &check_watch_id(0)),
        vec![entries[0].id]
    );
}

#[test]
fn reports_of_other_sources_are_kept() {
    let entries = pending(&["watch:send-it-2", "w1", "watch:ci"]);
    assert!(reports_from(&entries, &check_watch_id(0)).is_empty());
}

#[test]
fn only_the_check_reports_are_selected_among_others() {
    let entries = pending(&["w1", "watch:send-it-1", "watch:send-it-2"]);
    assert_eq!(
        reports_from(&entries, &check_watch_id(0)),
        vec![entries[1].id]
    );
}

#[test]
fn a_run_with_no_check_watch_stops_nothing() {
    assert_eq!(check_to_stop(false, 0), None);
}

#[test]
fn a_watched_step_stops_the_check_watch_of_that_step() {
    assert_eq!(check_to_stop(true, 2), Some(check_watch_id(2)));
}

#[test]
fn the_next_hold_waits_once_the_stopped_report_is_discarded() {
    let entries = pending(&["watch:send-it-1"]);
    assert!(!waits(&entries));
    let discarded = reports_from(&entries, &check_watch_id(0));
    assert!(waits(&remaining(&entries, &discarded)));
}

#[test]
fn a_takeover_leaves_no_check_report_whichever_chat_runs_it() {
    let entries = pending(&["watch:send-it-1", "w1", "watch:send-it-1"]);
    let discarded = reports_from(&entries, &check_watch_id(0));
    let left = remaining(&entries, &discarded);
    assert_eq!(left.len(), 1);
    assert!(reports_from(&left, &check_watch_id(0)).is_empty());
    assert!(waits(&left));
}
