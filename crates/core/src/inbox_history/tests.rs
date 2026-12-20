use super::*;
use crate::worker::{ReportStatus, WorkerId};
use std::num::NonZeroUsize;

fn report(worker: &str, secs: i64) -> Report {
    Report::from_worker(
        &WorkerId::parse(worker).unwrap(),
        DateTime::from_timestamp(secs, 0).unwrap(),
        ReportStatus::Done,
        format!("{worker} at {secs}"),
    )
}

fn id(n: u64) -> InboxId {
    n.to_string().parse().unwrap()
}

fn queued(n: u64, worker: &str, secs: i64) -> Entry {
    Entry {
        id: id(n),
        source: crate::inbox::ArrivalName::from_path(std::path::Path::new(worker)).unwrap(),
        report: report(worker, secs),
    }
}

fn left(n: u64, fate: Fate, worker: &str, secs: i64) -> Retired {
    Retired {
        id: id(n),
        fate,
        left_at: DateTime::UNIX_EPOCH,
        report: report(worker, secs),
    }
}

fn unread(position: usize) -> State {
    State::Unread(Position(NonZeroUsize::new(position).unwrap()))
}

fn shown(rows: &[Row]) -> Vec<(InboxId, State)> {
    rows.iter().map(|row| (row.id, row.state)).collect()
}

#[test]
fn recent_lists_unread_and_left_reports_newest_first() {
    let queue = [queued(2, "b", 20), queued(4, "d", 40)];
    let history = [
        left(3, Fate::Dropped, "c", 30),
        left(1, Fate::Sent, "a", 10),
        left(5, Fate::SendIt, "e", 50),
    ];
    assert_eq!(
        shown(&recent(&queue, &history)),
        [
            (id(5), State::Left(Fate::SendIt)),
            (id(4), unread(2)),
            (id(3), State::Left(Fate::Dropped)),
            (id(2), unread(1)),
            (id(1), State::Left(Fate::Sent)),
        ]
    );
}

#[test]
fn a_queued_id_is_unread_even_when_history_has_it() {
    let queue = [queued(1, "a", 10)];
    let history = [
        left(1, Fate::Sent, "a", 10),
        left(2, Fate::Sent, "b", 20),
        left(2, Fate::Dropped, "b", 20),
    ];
    assert_eq!(
        shown(&recent(&queue, &history)),
        [(id(2), State::Left(Fate::Dropped)), (id(1), unread(1))]
    );
}

#[test]
fn recent_keeps_only_the_last_fifty_that_left() {
    let queue = [queued(100, "queued", 0)];
    let history: Vec<Retired> = (1..=60)
        .map(|n| left(n, Fate::Sent, "w", 1000 - i64::try_from(n).unwrap()))
        .collect();
    let rows = recent(&queue, &history);
    let ids: Vec<InboxId> = rows.iter().map(|row| row.id).collect();
    let expected: Vec<InboxId> = (11..=60).map(id).chain([id(100)]).collect();
    assert_eq!(ids, expected);
}

#[test]
fn the_table_shows_id_position_state_and_age() {
    let queue = [queued(17, "GUZ-1", 940)];
    let history = [left(5, Fate::SendIt, "ci", 0)];
    let now = DateTime::from_timestamp(1000, 0).unwrap();
    assert_eq!(
        table(&recent(&queue, &history), now),
        "id 17  #1  GUZ-1  done  unread   1m\nid 5   -   ci     done  send-it  16m"
    );
    assert_eq!(table(&[], now), "No reports.");
}

#[test]
fn a_bad_history_line_is_skipped_and_named() {
    let good = serde_json::to_string(&left(1, Fate::SendIt, "a", 10)).unwrap();
    assert!(good.contains(r#""fate":"send-it""#), "{good}");
    let (rows, skipped) = decode(format!("{good}\nnot json\n{good}\n").as_bytes());
    assert_eq!(rows.len(), 2);
    let lines: Vec<Option<usize>> = skipped.iter().map(|s| s.index).collect();
    assert_eq!(lines, [Some(1)]);
}
