#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test code")]
#[allow(dead_code, reason = "each test crate uses a subset of the helpers")]
mod common;

use chrono::{DateTime, Utc};
use common::{Host, TestServer};
use ralph_core::schedule::{Task, TaskKind, TaskStatus};
use ralph_core::watch::{WatchKind, WatchSpec};
use ralph_core::watch_store::SavedWatch;
use ralph_server::{schedule_store::ScheduleStore, watch_store::WatchStore};
use serde_json::{json, Value};
use std::{fs, path::Path};

fn touch(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn seed(dir: &Path, id: &str, time: &str) {
    let at: DateTime<Utc> = DateTime::parse_from_rfc3339(time).unwrap().into();
    let task = Task {
        id: id.into(),
        kind: TaskKind::Command {
            command: "private-command".into(),
        },
        follow_up: Some("private-follow-up".into()),
        at,
        timeout_secs: None,
        status: TaskStatus::Pending,
        late: false,
        started: None,
        deadline: None,
        repeat: None,
    };
    let watch = SavedWatch::new(
        &WatchSpec {
            id: id.into(),
            command: "private-command".into(),
            follow_up: Some("private-follow-up".into()),
            kind: WatchKind::Normal,
            timeout: None,
            limit: None,
            cwd: None,
        },
        at,
    );
    ScheduleStore::new(dir.join("schedule"))
        .save(&task)
        .unwrap();
    WatchStore::new(dir.join("watches")).save(&watch).unwrap();
}

fn get(server: &TestServer, route: &str) -> (u16, String, Value) {
    let reply = server.exchange(
        "GET",
        &format!("/api/{route}?token={}", server.token()),
        Host::Own,
        &[],
    );
    let value = serde_json::from_slice(&reply.body_bytes).unwrap();
    (reply.status, reply.body, value)
}

#[test]
fn list_threads_are_sorted_and_private() {
    let server = TestServer::start_with_store(|root| {
        for (name, label, state, id, time) in [
            ("z", "A", "", "same", "2026-01-01T02:00:00Z"),
            (
                "a",
                "Z",
                r#", "parked":{"at":"t"}"#,
                "same",
                "2026-01-01T02:00:00Z",
            ),
            (
                "b",
                "Z",
                r#", "closed":true"#,
                "first",
                "2026-01-01T02:00:00Z",
            ),
            (
                "legacy",
                "",
                r#", "merged":{"at":"t","digest":"d"}"#,
                "last",
                "2026-01-01T03:00:00Z",
            ),
        ] {
            let dir = root.join("threads").join(name);
            let label = if label.is_empty() {
                String::new()
            } else {
                format!(r#", "name":"{label}""#)
            };
            touch(
                &dir.join("thread.json"),
                &format!(r#"{{"base":0,"created":"t"{label}{state}}}"#),
            );
            seed(&dir, id, time);
        }
        seed(root, "early", "2026-01-01T01:00:00Z");
        seed(root, "same", "2026-01-01T02:00:00Z");
        touch(&root.join("threads/a/schedule/bad.json"), "{");
        touch(&root.join("threads/a/watches/bad.json"), "{");
        touch(
            &root.join("threads/main/thread.json"),
            r#"{"base":0,"created":"t"}"#,
        );
        seed(
            &root.join("threads/main"),
            "invalid",
            "2026-01-01T00:00:00Z",
        );
        touch(&root.join("threads/no-meta/schedule/bad.json"), "{}");
    });
    for route in ["schedules", "watches"] {
        let (status, body, value) = get(&server, route);
        assert_eq!(status, 200);
        let rows = value["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 6);
        let found: Vec<_> = rows
            .iter()
            .map(|r| {
                (
                    r["id"].as_str().unwrap(),
                    r["thread"]["name"].as_str().unwrap(),
                    r["thread"]["label"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                ("early", "main", "main"),
                ("first", "b", "Z"),
                ("same", "a", "Z"),
                ("same", "main", "main"),
                ("same", "z", "A"),
                ("last", "legacy", "legacy")
            ]
        );
        assert!(!body.contains("private-"));
    }
    assert!(server
        .store_path()
        .join("threads/a/schedule/bad.json")
        .exists());
    assert!(server
        .store_path()
        .join("threads/a/watches/bad.json")
        .exists());
}

#[test]
fn list_threads_enumeration_failure_is_generic() {
    let server = TestServer::start_with_store(|root| {
        seed(root, "main", "2026-01-01T00:00:00Z");
        touch(&root.join("threads"), "private");
    });
    for route in ["schedules", "watches"] {
        let (status, _, value) = get(&server, route);
        assert_eq!(status, 500);
        assert_eq!(value, json!({"error": format!("{route} unavailable")}));
    }
}

#[cfg(unix)]
#[test]
fn list_threads_skip_unsafe_paths() {
    use std::os::unix::fs::symlink;
    let outside = tempfile::tempdir().unwrap();
    seed(outside.path(), "foreign", "2026-01-01T00:00:00Z");
    touch(
        &outside.path().join("thread.json"),
        r#"{"base":0,"created":"t"}"#,
    );
    let server = TestServer::start_with_store(|root| {
        seed(root, "real", "2026-01-01T01:00:00Z");
        for collection in ["schedule", "watches"] {
            let target = fs::read_dir(outside.path().join(collection))
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            let dir = root.join(collection);
            fs::hard_link(&target, dir.join("hard.json")).unwrap();
            symlink(&target, dir.join("linked.json")).unwrap();
            touch(
                &dir.join(".hidden.json"),
                &fs::read_to_string(&target).unwrap(),
            );
        }
        fs::create_dir_all(root.join("threads")).unwrap();
        symlink(outside.path(), root.join("threads/linked")).unwrap();
        let hard = root.join("threads/hard");
        fs::create_dir_all(&hard).unwrap();
        fs::hard_link(outside.path().join("thread.json"), hard.join("thread.json")).unwrap();
        seed(&hard, "hard", "2026-01-01T00:00:00Z");
        let linked = root.join("threads/meta");
        fs::create_dir_all(&linked).unwrap();
        symlink(
            outside.path().join("thread.json"),
            linked.join("thread.json"),
        )
        .unwrap();
        seed(&linked, "meta", "2026-01-01T00:00:00Z");
        let unsafe_dir = root.join("threads/unsafe");
        touch(
            &unsafe_dir.join("thread.json"),
            r#"{"base":0,"created":"t"}"#,
        );
        symlink(outside.path().join("schedule"), unsafe_dir.join("schedule")).unwrap();
        symlink(outside.path().join("watches"), unsafe_dir.join("watches")).unwrap();
    });
    for route in ["schedules", "watches"] {
        let (status, _, value) = get(&server, route);
        assert_eq!(status, 200);
        assert_eq!(value["rows"].as_array().unwrap().len(), 1);
        assert_eq!(value["rows"][0]["id"], "real");
        assert_eq!(value["rows"][0]["thread"]["name"], "main");
    }
}

#[cfg(unix)]
#[test]
fn linked_threads_parent_is_skipped() {
    let outside = tempfile::tempdir().unwrap();
    touch(
        &outside.path().join("t/thread.json"),
        r#"{"base":0,"created":"t"}"#,
    );
    seed(&outside.path().join("t"), "foreign", "2026-01-01T00:00:00Z");
    let server = TestServer::start_with_store(|root| {
        seed(root, "real", "2026-01-01T01:00:00Z");
        std::os::unix::fs::symlink(outside.path(), root.join("threads")).unwrap();
    });
    for route in ["schedules", "watches"] {
        let (status, _, value) = get(&server, route);
        assert_eq!(status, 200);
        assert_eq!(value["rows"].as_array().unwrap().len(), 1);
        assert_eq!(value["rows"][0]["id"], "real");
    }
}
