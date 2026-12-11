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
    fn created_is_normalised_to_whole_seconds_with_a_z_suffix() {
        let real = row(
            "real",
            ThreadState::Open,
            1,
            "2026-01-02T03:04:05.123456789+00:00",
        );
        let offset = row("offset", ThreadState::Open, 1, "2026-01-02T05:04:05+02:00");
        let snapshot = ThreadsSnapshot {
            rows: vec![real, offset],
            marks: BTreeMap::new(),
            head_messages: 1,
            tombstones: vec![],
        };
        let body = threads_body("chat", &snapshot, now());
        assert_eq!(rows(&body)[1]["created"], "2026-01-02T03:04:05Z");
        assert_eq!(rows(&body)[2]["created"], "2026-01-02T03:04:05Z");
    }

    #[test]
    fn created_that_does_not_parse_passes_through_unchanged() {
        let odd = row("odd", ThreadState::Open, 1, "yesterday-ish");
        let snapshot = ThreadsSnapshot {
            rows: vec![odd],
            marks: BTreeMap::new(),
            head_messages: 1,
            tombstones: vec![],
        };
        let body = threads_body("chat", &snapshot, now());
        assert_eq!(rows(&body)[1]["created"], "yesterday-ish");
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

    #[test]
    fn rows_follow_table_order_with_head_first_and_dropped_last() {
        let body = threads_body("chat", &fixture(), now());
        let order: Vec<(&str, &str, &str)> = rows(&body)
            .iter()
            .map(|row| {
                (
                    row["kind"].as_str().unwrap(),
                    row["name"].as_str().unwrap(),
                    row["state"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            order,
            [
                ("head", "main", "head"),
                ("thread", "lint-sweep", "open"),
                ("thread", "docs-pass", "parked"),
                ("thread", "cache-fix", "merged"),
                ("dropped", "old-idea", "dropped"),
            ]
        );
        assert!(body.get("threads").is_none());
        assert!(body.get("graph").is_none());
        assert!(body.get("head").is_none());
    }

    #[test]
    fn dropped_rows_are_in_rows_with_null_counts() {
        let body = threads_body("chat", &fixture(), now());
        let dropped = &rows(&body)[4];
        for key in [
            "age", "base", "created", "active", "messages", "workers", "unread",
        ] {
            assert_eq!(dropped[key], Value::Null, "{key}");
        }
        let head = &rows(&body)[0];
        assert_eq!(head["messages"], 4);
        assert_eq!(head["base"], Value::Null);
    }

    #[test]
    fn every_row_carries_its_graph_svg() {
        let body = threads_body("chat", &fixture(), now());
        let lanes = [
            Lane::Head,
            Lane::Open,
            Lane::Parked,
            Lane::Merged,
            Lane::Dropped,
        ];
        assert_eq!(rows(&body).len(), lanes.len());
        for (index, (row, lane)) in rows(&body).iter().zip(lanes).enumerate() {
            let expected = graph_svg(&lane_cells(lane, index + 1 == lanes.len()));
            assert_eq!(row["svg"], expected.as_str(), "{}", row["name"]);
            assert!(expected.starts_with("<r-graph><svg"));
        }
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
    const HEAD: &str = "M4 12V25";
    const BRANCH: &str = "class=\"ln plain h\"";

    #[test]
    fn the_last_row_ends_the_trunk_at_the_curve() {
        let mut snapshot = fixture();
        snapshot.tombstones = vec![];
        let body = threads_body("chat", &snapshot, now());
        let last = rows(&body).len() - 1;
        assert!(svg_of(&body, last).contains(CURVE));
        assert!(!svg_of(&body, last).contains(TRUNK));
    }

    #[test]
    fn a_dropped_row_that_is_not_last_continues_the_trunk() {
        let mut snapshot = fixture();
        snapshot.tombstones = vec![tomb("a-idea"), tomb("b-idea")];
        let body = threads_body("chat", &snapshot, now());
        let first_dropped = svg_of(&body, 4);
        assert!(first_dropped.contains(TRUNK));
        assert!(first_dropped.contains("M4 12H8"));
        assert!(!first_dropped.contains('Q'));
        assert!(svg_of(&body, 5).contains(CURVE));
    }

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

    #[test]
    fn a_single_thread_under_the_head_is_the_last_row() {
        let mut snapshot = empty();
        snapshot.rows.push(row(
            "only",
            ThreadState::Parked("2026-01-03T00:00:00Z".to_string()),
            1,
            "2026-01-02T00:00:00Z",
        ));
        let body = threads_body("chat", &snapshot, now());
        assert!(!svg_of(&body, 0).contains('Q'));
        assert!(svg_of(&body, 1).contains(CURVE));
    }

    #[test]
    fn a_head_alone_keeps_its_plain_dot() {
        let body = threads_body("chat", &empty(), now());
        assert_eq!(rows(&body).len(), 1);
        assert_eq!(svg_of(&body, 0), graph_svg(&lane_cells(Lane::Head, true)));
        assert!(svg_of(&body, 0).contains(HEAD));
        assert!(!svg_of(&body, 0).contains(BRANCH));
        assert!(!svg_of(&body, 0).contains('Q'));
    }

    #[test]
    fn no_row_carries_a_cells_key() {
        let body = threads_body("chat", &fixture(), now());
        assert_eq!(rows(&body).len(), 5);
        for row in rows(&body) {
            assert!(row.get("cells").is_none(), "{}", row["name"]);
            assert!(row.get("svg").is_some(), "{}", row["name"]);
        }
    }

    #[test]
    fn open_threads_have_null_age() {
        let body = threads_body("chat", &fixture(), now());
        assert_eq!(rows(&body)[1]["age"], Value::Null);
        assert_eq!(rows(&body)[2]["age"], "4d ago");
    }

    fn marked(name: &str, state: ThreadState, mark: ThreadMark) -> ThreadsSnapshot {
        ThreadsSnapshot {
            rows: vec![row(name, state, 1, "2026-01-02T00:00:00Z")],
            marks: BTreeMap::from([(name.to_string(), mark)]),
            head_messages: 1,
            tombstones: vec![],
        }
    }

    fn closed_mark() -> ThreadMark {
        ThreadMark {
            closed: true,
            auto: None,
        }
    }

    fn auto_mark(auto: ralph_core::chat_thread::AutoMode) -> ThreadMark {
        ThreadMark {
            closed: false,
            auto: Some(auto),
        }
    }

    #[test]
    fn a_closed_open_thread_has_state_closed() {
        let snapshot = marked("shut", ThreadState::Open, closed_mark());
        let body = threads_body("chat", &snapshot, now());
        assert_eq!(rows(&body)[1]["state"], "closed");
        assert_eq!(rows(&body)[1]["age"], Value::Null);
    }

    #[test]
    fn a_closed_thread_keeps_the_open_lane_graph() {
        let snapshot = marked("shut", ThreadState::Open, closed_mark());
        let body = threads_body("chat", &snapshot, now());
        let expected = graph_svg(&lane_cells(Lane::Open, true));
        assert_eq!(rows(&body)[1]["svg"], expected.as_str());
    }

    #[test]
    fn a_closed_flag_does_not_hide_a_parked_or_merged_state() {
        let at = "2026-01-03T00:00:00Z".to_string();
        let parked = marked("p", ThreadState::Parked(at.clone()), closed_mark());
        let merged = marked("m", ThreadState::Merged(at), closed_mark());
        assert_eq!(
            rows(&threads_body("chat", &parked, now()))[1]["state"],
            "parked"
        );
        assert_eq!(
            rows(&threads_body("chat", &merged, now()))[1]["state"],
            "merged"
        );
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

    #[test]
    fn a_closed_auto_thread_has_state_closed_and_its_mode() {
        let mark = ThreadMark {
            closed: true,
            auto: Some(ralph_core::chat_thread::AutoMode::Merge),
        };
        let snapshot = marked("both", ThreadState::Open, mark);
        let body = threads_body("chat", &snapshot, now());
        assert_eq!(rows(&body)[1]["state"], "closed");
        assert_eq!(rows(&body)[1]["auto"], "merge");
    }

    #[test]
    fn unmarked_rows_have_a_null_auto_and_keep_their_states() {
        let body = threads_body("chat", &fixture(), now());
        let states: Vec<&str> = rows(&body)
            .iter()
            .map(|row| row["state"].as_str().unwrap())
            .collect();
        assert_eq!(states, ["head", "open", "parked", "merged", "dropped"]);
        for index in 1..=3 {
            assert_eq!(rows(&body)[index]["auto"], Value::Null, "row {index}");
        }
    }
}
