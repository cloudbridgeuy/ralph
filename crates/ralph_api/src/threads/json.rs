use crate::render::graph_svg;
use crate::threads::cells::{lane_cells, Lane};
use chrono::{DateTime, SecondsFormat, Utc};
use ralph_core::chat_thread::AutoMode;
use ralph_core::chat_thread_log::Tombstone;
use ralph_core::chat_thread_table::{ago, ThreadRow, ThreadState};
use ralph_server::chat::memory::{ThreadMark, ThreadsSnapshot};
use serde_json::{json, Value};

fn state_name(state: &ThreadState, mark: ThreadMark) -> &'static str {
    match state {
        ThreadState::Open if mark.closed => "closed",
        ThreadState::Open => "open",
        ThreadState::Parked(_) => "parked",
        ThreadState::Merged(_) => "merged",
    }
}

fn auto_name(auto: AutoMode) -> &'static str {
    match auto {
        AutoMode::Merge => "merge",
        AutoMode::Drop => "drop",
    }
}

fn state_age(state: &ThreadState, now: DateTime<Utc>) -> Option<String> {
    match state {
        ThreadState::Open => None,
        ThreadState::Parked(at) | ThreadState::Merged(at) => ago(at, now),
    }
}

fn created_text(created: &str) -> String {
    DateTime::parse_from_rfc3339(created)
        .map(|at| {
            at.with_timezone(&Utc)
                .to_rfc3339_opts(SecondsFormat::Secs, true)
        })
        .unwrap_or_else(|_| created.to_string())
}

fn thread_row(row: &ThreadRow, mark: ThreadMark, now: DateTime<Utc>, last: bool) -> Value {
    json!({
        "kind": "thread",
        "id": row.id,
        "name": row.name,
        "state": state_name(&row.state, mark),
        "auto": mark.auto.map(auto_name),
        "age": state_age(&row.state, now),
        "base": row.base,
        "created": created_text(&row.created),
        "active": row.last.as_deref().and_then(|at| ago(at, now)),
        "messages": row.messages,
        "workers": row.workers,
        "unread": row.unread,
        "svg": lane_svg(state_lane(&row.state), last),
    })
}

fn lane_svg(lane: Lane, last: bool) -> String {
    graph_svg(&lane_cells(lane, last))
}

fn state_lane(state: &ThreadState) -> Lane {
    match state {
        ThreadState::Open => Lane::Open,
        ThreadState::Parked(_) => Lane::Parked,
        ThreadState::Merged(_) => Lane::Merged,
    }
}

fn head_row(messages: usize, last: bool) -> Value {
    json!({
        "kind": "head",
        "name": "main",
        "state": "head",
        "age": null,
        "base": null,
        "created": null,
        "active": null,
        "messages": messages,
        "workers": null,
        "unread": null,
        "svg": lane_svg(Lane::Head, last),
    })
}

fn dropped_row(tombstone: &Tombstone, last: bool) -> Value {
    let label = tombstone
        .label
        .as_ref()
        .map_or(tombstone.name.as_str(), |l| l.as_str());
    json!({
        "kind": "dropped",
        "id": tombstone.name.as_str(),
        "name": label,
        "state": "dropped",
        "age": null,
        "base": null,
        "created": null,
        "active": null,
        "messages": null,
        "workers": null,
        "unread": null,
        "svg": lane_svg(Lane::Dropped, last),
    })
}

fn dropped_in_name_order(tombstones: &[Tombstone]) -> Vec<&Tombstone> {
    let mut sorted: Vec<&Tombstone> = tombstones.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    sorted
}

pub(crate) fn threads_body(store: &str, snapshot: &ThreadsSnapshot, now: DateTime<Utc>) -> Value {
    let dropped = dropped_in_name_order(&snapshot.tombstones);
    let total = 1 + snapshot.rows.len() + dropped.len();
    let is_last = |index: usize| index + 1 == total;
    let threads = snapshot.rows.iter().enumerate().map(|(index, row)| {
        let mark = snapshot.marks.get(&row.id).copied().unwrap_or_default();
        thread_row(row, mark, now, is_last(index + 1))
    });
    let tombstones = dropped
        .into_iter()
        .enumerate()
        .map(|(index, tombstone)| dropped_row(tombstone, is_last(1 + snapshot.rows.len() + index)));
    let rows: Vec<Value> = std::iter::once(head_row(snapshot.head_messages, is_last(0)))
        .chain(threads)
        .chain(tombstones)
        .collect();
    json!({"store": store, "rows": rows})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::golden::assert_golden_in;
    use std::collections::BTreeMap;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-01-07T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn row(name: &str, state: ThreadState, base: usize, created: &str) -> ThreadRow {
        ThreadRow {
            id: name.to_string(),
            name: name.to_string(),
            state,
            live: ralph_core::chat_thread_table::ThreadLive::Idle,
            current: false,
            base,
            created: created.to_string(),
            last: None,
            messages: 2,
            workers: 0,
            unread: 0,
        }
    }

    fn fixture() -> ThreadsSnapshot {
        let mut open = row("lint-sweep", ThreadState::Open, 2, "2026-01-02T00:00:00Z");
        open.last = Some("2026-01-06T23:00:00Z".to_string());
        open.workers = 1;
        open.unread = 3;
        let parked_at = "2026-01-03T00:00:00Z";
        let merged_at = "2026-01-05T00:00:00Z";
        ThreadsSnapshot {
            rows: vec![
                open,
                row(
                    "docs-pass",
                    ThreadState::Parked(parked_at.to_string()),
                    1,
                    "2026-01-01T00:00:00Z",
                ),
                row(
                    "cache-fix",
                    ThreadState::Merged(merged_at.to_string()),
                    3,
                    "2026-01-04T00:00:00Z",
                ),
            ],
            marks: BTreeMap::new(),
            head_messages: 4,
            tombstones: vec![Tombstone {
                label: None,
                name: ralph_core::chat_thread::ThreadId::parse("old-idea").unwrap(),
                base: 2,
                created: "2025-12-30T00:00:00Z".to_string(),
                dropped_at: "2026-01-06T00:00:00Z".to_string(),
            }],
        }
    }

    #[test]
    fn a_created_that_parses_is_whole_utc_seconds_and_any_other_is_unchanged() {
        for (name, created, expected) in [
            (
                "fraction",
                "2026-01-02T03:04:05.123456789+00:00",
                "2026-01-02T03:04:05Z",
            ),
            (
                "offset",
                "2026-01-02T05:04:05+02:00",
                "2026-01-02T03:04:05Z",
            ),
            ("not a time", "yesterday-ish", "yesterday-ish"),
        ] {
            let mut snapshot = empty();
            snapshot
                .rows
                .push(row("odd", ThreadState::Open, 1, created));
            let body = threads_body("chat", &snapshot, now());
            assert_eq!(rows(&body)[1]["created"], expected, "{name}");
        }
    }

    fn empty() -> ThreadsSnapshot {
        ThreadsSnapshot {
            rows: vec![],
            marks: BTreeMap::new(),
            head_messages: 0,
            tombstones: vec![],
        }
    }

    fn pretty(value: &Value) -> String {
        serde_json::to_string_pretty(value).unwrap()
    }

    #[test]
    fn threads_body_golden() {
        let body = threads_body("chat", &fixture(), now());
        assert_golden_in("", "txt", "threads", &pretty(&body));
    }

    #[test]
    fn threads_body_empty_golden() {
        let body = threads_body("chat", &empty(), now());
        assert_golden_in("", "txt", "threads_empty", &pretty(&body));
    }

    fn rows(body: &Value) -> &Vec<Value> {
        body["rows"].as_array().unwrap()
    }

    fn tomb(name: &str) -> Tombstone {
        Tombstone {
            label: None,
            name: ralph_core::chat_thread::ThreadId::parse(name).unwrap(),
            base: 2,
            created: "2025-12-30T00:00:00Z".to_string(),
            dropped_at: "2026-01-06T00:00:00Z".to_string(),
        }
    }

    fn svg_of(body: &Value, index: usize) -> &str {
        rows(body)[index]["svg"].as_str().unwrap()
    }

    const CURVE: &str = "M4 -1V8Q4 12 8 12";
    const TRUNK: &str = "M4 -1V25";

    fn demo_snapshot() -> ThreadsSnapshot {
        let mut snapshot = fixture();
        snapshot.rows.insert(
            1,
            row("auth-rework", ThreadState::Open, 1, "2026-01-02T00:00:00Z"),
        );
        snapshot.tombstones = vec![tomb("a-idea"), tomb("b-idea")];
        snapshot
    }

    #[test]
    fn exactly_one_row_curves_and_it_is_the_last_in_the_demo_shape() {
        let body = threads_body("chat", &demo_snapshot(), now());
        let count = rows(&body).len();
        assert_eq!(count, 7);
        let curved: Vec<usize> = (0..count)
            .filter(|index| svg_of(&body, *index).contains('Q'))
            .collect();
        assert_eq!(curved, [count - 1]);
        for index in 1..count - 1 {
            assert!(svg_of(&body, index).contains(TRUNK), "row {index}");
            assert!(svg_of(&body, index).contains("M4 12H8"), "row {index}");
        }
        assert!(!svg_of(&body, 0).contains('Q'));
    }

    #[test]
    fn without_dropped_rows_the_last_open_row_ends_the_trunk() {
        let mut snapshot = fixture();
        snapshot.tombstones = vec![];
        snapshot.rows.truncate(1);
        snapshot
            .rows
            .push(row("tail", ThreadState::Open, 1, "2026-01-02T00:00:00Z"));
        let body = threads_body("chat", &snapshot, now());
        assert_eq!(rows(&body).len(), 3);
        assert!(svg_of(&body, 1).contains(TRUNK));
        assert!(!svg_of(&body, 1).contains('Q'));
        assert!(svg_of(&body, 2).contains(CURVE));
        assert!(!svg_of(&body, 2).contains(TRUNK));
    }

    fn marked(name: &str, state: ThreadState, mark: ThreadMark) -> ThreadsSnapshot {
        ThreadsSnapshot {
            rows: vec![row(name, state, 1, "2026-01-02T00:00:00Z")],
            marks: BTreeMap::from([(name.to_string(), mark)]),
            head_messages: 1,
            tombstones: vec![],
        }
    }

    fn auto_mark(auto: ralph_core::chat_thread::AutoMode) -> ThreadMark {
        ThreadMark {
            closed: false,
            auto: Some(auto),
        }
    }

    #[test]
    fn a_closed_mark_shows_only_on_an_open_thread() {
        let at = "2026-01-03T00:00:00Z".to_string();
        for (name, state, auto, expected, word) in [
            ("open", ThreadState::Open, None, "closed", Value::Null),
            (
                "open with auto merge",
                ThreadState::Open,
                Some(ralph_core::chat_thread::AutoMode::Merge),
                "closed",
                "merge".into(),
            ),
            (
                "parked",
                ThreadState::Parked(at.clone()),
                None,
                "parked",
                Value::Null,
            ),
            (
                "merged",
                ThreadState::Merged(at),
                None,
                "merged",
                Value::Null,
            ),
        ] {
            let mark = ThreadMark { closed: true, auto };
            let body = threads_body("chat", &marked("shut", state, mark), now());
            assert_eq!(rows(&body)[1]["state"], expected, "{name}");
            assert_eq!(rows(&body)[1]["auto"], word, "{name}");
        }
    }

    #[test]
    fn a_closed_open_thread_has_no_age_and_the_open_lane_graph() {
        let mark = ThreadMark {
            closed: true,
            auto: None,
        };
        let body = threads_body("chat", &marked("shut", ThreadState::Open, mark), now());
        assert_eq!(rows(&body)[1]["age"], Value::Null);
        let expected = graph_svg(&lane_cells(Lane::Open, true));
        assert_eq!(rows(&body)[1]["svg"], expected.as_str());
    }

    #[test]
    fn an_auto_thread_stays_open_and_carries_its_mode() {
        for (mode, word) in [
            (ralph_core::chat_thread::AutoMode::Merge, "merge"),
            (ralph_core::chat_thread::AutoMode::Drop, "drop"),
        ] {
            let snapshot = marked("auto-one", ThreadState::Open, auto_mark(mode));
            let body = threads_body("chat", &snapshot, now());
            assert_eq!(rows(&body)[1]["state"], "open");
            assert_eq!(rows(&body)[1]["auto"], word);
        }
    }
}
