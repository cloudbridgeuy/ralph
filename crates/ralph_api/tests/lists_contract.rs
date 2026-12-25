#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test code")]
#[allow(dead_code, reason = "each test crate uses a subset of the helpers")]
mod common;

use chrono::{DateTime, Utc};
use common::{assert_golden, Host, Reply, TestServer};
use ralph_core::chat_memory::{encode_entry, NewEntry, Role};
use ralph_core::schedule::{Task, TaskKind, TaskStatus};
use ralph_core::schedule_repeat::Repeat;
use ralph_core::schedule_request::SCHEDULE_DIR;
use ralph_core::watch::{WatchKind, WatchSpec};
use ralph_core::watch_store::{SavedWatch, WATCHES_DIR};
use ralph_core::worker::{
    activity_path, blocked_path, encode_spawn_record, gone_path, spawn_record_path,
    unreported_path, waiting_path, SpawnRecord, AGY_OWNER_DIR, CLAUDE_OWNER_DIR, CODEX_OWNER_DIR,
    CURSOR_OWNER_DIR, OPENCODE_OWNER_DIR,
};
use ralph_server::schedule_store::ScheduleStore;
use ralph_server::watch_store::WatchStore;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::time::Duration;

fn utc(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
        .unwrap()
        .with_timezone(&Utc)
}

fn task(id: &str, kind: TaskKind, at: &str, status: TaskStatus) -> Task {
    Task {
        id: id.to_string(),
        kind,
        follow_up: Some("follow-up: read /Users/alice/notes and tell me".to_string()),
        at: utc(at),
        timeout_secs: None,
        status,
        late: false,
        started: None,
        deadline: None,
        repeat: None,
    }
}

fn command(text: &str) -> TaskKind {
    TaskKind::Command {
        command: text.to_string(),
    }
}

fn tasks() -> Vec<Task> {
    let mut nightly = task(
        "nightly",
        command("/Users/alice/secret/run.sh --token sk-live-0123456789abcdef"),
        "2026-03-01T02:00:00Z",
        TaskStatus::Pending,
    );
    nightly.repeat = Some(Repeat::Daily {
        daily: "02:00".to_string(),
    });
    let mut review = task(
        "review",
        TaskKind::Worker {
            brief: "brief: curl -H 'Authorization: Bearer ghp_TOKEN' https://x.test".to_string(),
        },
        "2026-03-01T01:00:00Z",
        TaskStatus::Running,
    );
    review.late = true;
    review.timeout_secs = Some(7200);
    review.deadline = Some(utc("2026-03-01T03:00:00Z"));
    let probe = task(
        "probe",
        command("curl -H 'Authorization: Bearer ghp_TOKEN' https://x.test"),
        "2026-03-02T09:30:00Z",
        TaskStatus::Proposed,
    );
    vec![nightly, review, probe]
}

fn save_all(store: &Path, tasks: &[Task]) {
    let schedule = ScheduleStore::new(store.join(SCHEDULE_DIR));
    for task in tasks {
        schedule.save(task).unwrap();
    }
}

const LIST_ROUTES: [&str; 3] = ["schedules", "watches", "workers"];

fn send(server: &TestServer, method: &str, route: &str) -> Reply {
    let target = format!("/api/{route}?token={}", server.token());
    server.exchange(method, &target, Host::Own, &[])
}

fn json_of(reply: &Reply) -> Value {
    serde_json::from_slice(&reply.body_bytes).unwrap()
}

fn store_name(server: &TestServer) -> String {
    server
        .store_path()
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .to_string()
}

#[test]
fn lists_with_missing_or_empty_dirs_have_empty_rows() {
    let missing = TestServer::start();
    let empty = TestServer::start_with_store(|dir| {
        for name in [
            SCHEDULE_DIR,
            WATCHES_DIR,
            CLAUDE_OWNER_DIR,
            CURSOR_OWNER_DIR,
            AGY_OWNER_DIR,
        ] {
            fs::create_dir_all(dir.join(name)).unwrap();
        }
    });
    for (dirs, server) in [("missing", &missing), ("empty", &empty)] {
        for route in LIST_ROUTES {
            let reply = send(server, "GET", route);
            assert_eq!(reply.status, 200, "{route} {dirs}: {}", reply.body);
            assert_eq!(json_of(&reply)["rows"], json!([]), "{route} {dirs}");
        }
    }
}

#[test]
fn lists_without_a_store_are_404() {
    let server = TestServer::start();
    fs::remove_dir_all(server.store_path()).unwrap();
    for route in LIST_ROUTES {
        let reply = send(&server, "GET", route);
        assert_eq!(reply.status, 404, "{route}: {}", reply.body);
        assert_eq!(
            json_of(&reply),
            json!({"error": "store not found"}),
            "{route}"
        );
    }
}

#[test]
fn lists_refuse_post_and_allow_get() {
    let server = TestServer::start();
    for route in LIST_ROUTES {
        let reply = send(&server, "POST", route);
        assert_eq!(reply.status, 405, "{route}");
        assert!(
            reply
                .headers
                .iter()
                .any(|(name, value)| name == "Allow" && value == "GET"),
            "{route}"
        );
    }
}

#[test]
fn schedules_body_matches_the_golden_and_leaks_nothing() {
    let server = TestServer::start_with_store(|dir| {
        save_all(dir, &tasks());
        touch(
            &dir.join("threads/t1/thread.json"),
            r#"{"base":0,"created":"t","name":"Release"}"#,
        );
        save_all(&dir.join("threads/t1"), &tasks()[..1]);
    });
    let reply = send(&server, "GET", "schedules");
    let name = store_name(&server);
    let leaks = [
        "/Users",
        "sk-live",
        "Bearer",
        "curl",
        "ghp_TOKEN",
        "follow-up",
        "brief",
        server.store_path().to_str().unwrap(),
    ];
    for leak in leaks {
        assert!(!reply.body.contains(leak), "{leak}");
    }
    assert_golden(
        "lists/schedules",
        &reply.redacting(&[(name.as_str(), "store")]),
    );
}

fn watch(
    id: &str,
    command: &str,
    kind: WatchKind,
    timeout: Option<u64>,
    start: &str,
) -> SavedWatch {
    SavedWatch::new(
        &WatchSpec {
            id: id.to_string(),
            command: command.to_string(),
            follow_up: Some("follow-up: read /Users/alice/notes and tell me".to_string()),
            kind,
            timeout: timeout.map(Duration::from_secs),
            limit: timeout.map(Duration::from_secs),
            cwd: None,
        },
        utc(start),
    )
}

fn watches() -> Vec<SavedWatch> {
    let mut quiet = watch(
        "w2",
        "sleep 600",
        WatchKind::Persistent,
        None,
        "2026-03-01T09:05:00Z",
    );
    quiet.follow_up = None;
    vec![
        quiet,
        watch(
            "w1",
            "curl -H 'Authorization: Bearer ghp_TOKEN' https://x.test /Users/alice/secret/run.sh sk-live-0123456789abcdef",
            WatchKind::Normal,
            Some(3600),
            "2026-03-01T09:00:00Z",
        ),
    ]
}

fn save_watches(store: &Path, watches: &[SavedWatch]) {
    let saved = WatchStore::new(store.join(WATCHES_DIR));
    for watch in watches {
        saved.save(watch).unwrap();
    }
}

#[test]
fn watches_body_matches_the_golden_and_leaks_nothing() {
    let server = TestServer::start_with_store(|dir| {
        save_watches(dir, &watches());
        touch(
            &dir.join("threads/t1/thread.json"),
            r#"{"base":0,"created":"t","name":"Release"}"#,
        );
        save_watches(&dir.join("threads/t1"), &watches()[..1]);
    });
    let reply = send(&server, "GET", "watches");
    let name = store_name(&server);
    let leaks = [
        "/Users",
        "sk-live",
        "Bearer",
        "curl",
        "ghp_TOKEN",
        "follow-up",
        server.store_path().to_str().unwrap(),
    ];
    for leak in leaks {
        assert!(!reply.body.contains(leak), "{leak}");
    }
    assert_golden(
        "lists/watches",
        &reply.redacting(&[(name.as_str(), "store")]),
    );
}

const LEAKY: &str =
    "curl -H 'Authorization: Bearer ghp_TOKEN' /Users/alice/secret/run.sh sk-live-0123456789abcdef";

fn touch(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn owner(store: &Path, dir: &str, id: &str) {
    touch(&store.join(dir).join(id), "");
}

fn worker_store(store: &Path) {
    owner(store, CLAUDE_OWNER_DIR, "alpha");
    owner(store, CURSOR_OWNER_DIR, "bravo");
    owner(store, AGY_OWNER_DIR, "charlie");
    owner(store, CODEX_OWNER_DIR, "delta");
    owner(store, OPENCODE_OWNER_DIR, "echo");
    owner(store, CLAUDE_OWNER_DIR, "foxtrot");
    let blocked = json!({
        "request_id": "r1", "pending": ["r1", "r2"], "tool": "Bash", "summary": LEAKY,
    });
    touch(&blocked_path(store, "alpha"), &blocked.to_string());
    touch(&waiting_path(store, "bravo"), LEAKY);
    touch(&activity_path(store, "charlie"), "5 failed");
    touch(&gone_path(store, "delta"), LEAKY);
    touch(&unreported_path(store, "echo"), LEAKY);
    let record = SpawnRecord {
        ticket: Some("GUZ-1".to_string()),
        placement: ralph_core::worker::SpawnPlacement::Lane {
            repo: "/Users/alice/repo".into(),
            lane: "/Users/alice/lane".into(),
        },
        base_sha: Some("0123456789abcdef".to_string()),
        ..SpawnRecord::default()
    };
    touch(
        &spawn_record_path(store, "alpha"),
        &encode_spawn_record(&record).unwrap(),
    );
    let report = encode_entry(&NewEntry {
        role: Role::Worker,
        at: "2026-03-01T09:00:00Z".to_string(),
        text: format!("[worker alpha · done]\nfinished {LEAKY}"),
    })
    .unwrap();
    touch(&store.join("log.jsonl"), &report);
}

#[test]
fn workers_keep_their_own_thread_and_report() {
    const CASES: [(&str, &str, &str, &str, &str, &str); 3] = [
        (
            "main",
            "main",
            "GUZ-1",
            "done",
            "2026-01-01T00:00:00Z",
            "waiting",
        ),
        (
            "t1",
            "Release",
            "GUZ-2",
            "question",
            "2026-01-02T00:00:00Z",
            "failed",
        ),
        (
            "t2",
            "Release",
            "GUZ-3",
            "blocked",
            "2026-01-03T00:00:00Z",
            "gone",
        ),
    ];
    let server = TestServer::start_with_store(|root| {
        for (name, _, ticket, status, time, state) in CASES {
            let dir = if name == "main" {
                root.to_path_buf()
            } else {
                root.join("threads").join(name)
            };
            if name != "main" {
                touch(
                    &dir.join("thread.json"),
                    r#"{"base":0,"created":"t","name":"Release"}"#,
                );
            }
            owner(&dir, CLAUDE_OWNER_DIR, "same");
            touch(
                &spawn_record_path(&dir, "same"),
                &encode_spawn_record(&SpawnRecord {
                    ticket: Some(ticket.into()),
                    ..SpawnRecord::default()
                })
                .unwrap(),
            );
            match state {
                "waiting" => touch(&waiting_path(&dir, "same"), ""),
                "failed" => touch(&activity_path(&dir, "same"), "5 failed"),
                _ => touch(&gone_path(&dir, "same"), "left"),
            }
            touch(
                &dir.join("log.jsonl"),
                &encode_entry(&NewEntry {
                    role: Role::Worker,
                    at: time.into(),
                    text: format!("[worker same · {status}]\nprivate"),
                })
                .unwrap(),
            );
        }
    });
    let reply = send(&server, "GET", "workers");
    assert_eq!(reply.status, 200);
    let rows = json_of(&reply)["rows"].clone();
    assert_eq!(rows.as_array().unwrap().len(), 3);
    for (i, (name, label, ticket, status, time, state)) in CASES.iter().enumerate() {
        assert_eq!(rows[i]["thread"], json!({"name": name, "label": label}));
        assert_eq!(rows[i]["ticket"], *ticket);
        assert_eq!(rows[i]["last_report_status"], *status);
        assert_eq!(rows[i]["last_report_at"], *time);
        assert_eq!(rows[i]["state"], *state);
    }
}

#[test]
fn workers_body_matches_the_golden_and_leaks_nothing() {
    let server = TestServer::start_with_store(|store| {
        worker_store(store);
        let thread = store.join("threads/t1");
        touch(
            &thread.join("thread.json"),
            r#"{"base":0,"created":"t","name":"Release"}"#,
        );
        owner(&thread, CLAUDE_OWNER_DIR, "alpha");
    });
    let reply = send(&server, "GET", "workers");
    let name = store_name(&server);
    let leaks = [
        "/Users",
        "sk-live",
        "Bearer",
        "curl",
        "ghp_TOKEN",
        "finished",
        "0123456789abcdef",
        "Bash",
        server.store_path().to_str().unwrap(),
    ];
    for leak in leaks {
        assert!(!reply.body.contains(leak), "{leak}");
    }
    assert_golden(
        "lists/workers",
        &reply.redacting(&[(name.as_str(), "store")]),
    );
}

const PLANTED: &str = "sk-live-0123456789abcdef";

#[test]
fn schedules_repeat_with_free_text_is_not_returned() {
    let server = TestServer::start_with_store(|dir| {
        let mut planted = task(
            "planted",
            command("true"),
            "2026-03-01T02:00:00Z",
            TaskStatus::Pending,
        );
        planted.repeat = Some(Repeat::Daily {
            daily: PLANTED.to_string(),
        });
        save_all(dir, &[planted]);
    });
    let reply = send(&server, "GET", "schedules");
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert!(!reply.body.contains("sk-live"), "{}", reply.body);
    assert_eq!(json_of(&reply)["rows"][0]["repeat"], Value::Null);
}

#[test]
fn workers_planted_ticket_and_report_status_are_not_returned() {
    // The harness is a fixed label chosen from OWNER_DIRS in worker_facts, never
    // read from a file, so it cannot carry free text. The state, tone and
    // pending_count are fixed words or a number.
    let server = TestServer::start_with_store(|store| {
        owner(store, CLAUDE_OWNER_DIR, "alpha");
        let record = SpawnRecord {
            ticket: Some(PLANTED.to_string()),
            ..SpawnRecord::default()
        };
        touch(
            &spawn_record_path(store, "alpha"),
            &encode_spawn_record(&record).unwrap(),
        );
        let report = encode_entry(&NewEntry {
            role: Role::Worker,
            at: "2026-03-01T09:00:00Z".to_string(),
            text: format!("[worker alpha · {PLANTED}]\nbody"),
        })
        .unwrap();
        touch(&store.join("log.jsonl"), &report);
    });
    let reply = send(&server, "GET", "workers");
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert!(!reply.body.contains("sk-live"), "{}", reply.body);
    assert!(!reply.body.contains("body"), "{}", reply.body);
    let row = json_of(&reply)["rows"][0].clone();
    assert_eq!(row["last_report_status"], Value::Null);
}
