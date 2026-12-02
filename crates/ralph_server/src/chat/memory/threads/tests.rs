use super::*;
use crate::chat::memory::Store;
use crate::chat::thread::thread_dir;
use ralph_core::chat_memory::Role;
use ralph_core::chat_thread::{AutoMode, Merged, Parked, ThreadId, THREAD_FILE};
use ralph_core::chat_thread_log::{tombstone_line, DROPPED_FILE};
use ralph_core::worker::{gone_path, OPENCODE_OWNER_DIR};
use std::fs::{self, File};
use std::time::{Duration, UNIX_EPOCH};

fn name(s: &str) -> ThreadId {
    ThreadId::parse(s).unwrap()
}

fn meta(base: usize, created: &str) -> ThreadMeta {
    ThreadMeta {
        name: None,
        base,
        created: created.to_string(),
        merged: None,
        parked: None,
        auto: None,
        model: None,
        closed: false,
        refused: None,
    }
}

fn seed(main: &Path, thread: &str, meta: &ThreadMeta, messages: usize, mtime_secs: u64) {
    let dir = thread_dir(main, &name(thread));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(THREAD_FILE), serde_json::to_string(meta).unwrap()).unwrap();
    let store = Store::new(dir.clone());
    for i in 0..messages {
        store.append(Role::User, &format!("note {i}")).unwrap();
    }
    File::options()
        .write(true)
        .open(dir.join("log.jsonl"))
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(mtime_secs))
        .unwrap();
}

fn seeded_store() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let main = root.path();
    let store = Store::new(main.to_path_buf());
    for i in 0..4 {
        store.append(Role::User, &format!("main {i}")).unwrap();
    }
    seed(
        main,
        "lint-sweep",
        &meta(2, "2026-01-02T00:00:00Z"),
        3,
        1_800_000_000,
    );
    let mut parked = meta(1, "2026-01-01T00:00:00Z");
    parked.parked = Some(Parked {
        at: "2026-01-03T00:00:00Z".to_string(),
    });
    seed(main, "docs-pass", &parked, 1, 1_800_000_100);
    let mut merged = meta(3, "2026-01-04T00:00:00Z");
    merged.merged = Some(Merged {
        at: "2026-01-05T00:00:00Z".to_string(),
        digest: "done".to_string(),
        landed: Some(4),
    });
    seed(main, "cache-fix", &merged, 2, 1_800_000_200);
    let gone = name("old-idea");
    let line = tombstone_line(
        &gone,
        &meta(2, "2025-12-30T00:00:00Z"),
        "2026-01-06T00:00:00Z",
    );
    fs::write(main.join("threads").join(DROPPED_FILE), line).unwrap();
    root
}

fn rendered(snapshot: &ThreadsSnapshot) -> String {
    let mut out = format!("head_messages {}\n", snapshot.head_messages);
    for row in &snapshot.rows {
        out.push_str(&format!(
            "row {} {:?} base={} created={} active={} messages={} workers={} unread={}\n",
            row.name,
            row.state,
            row.base,
            row.created,
            row.active.as_deref().unwrap_or("-"),
            row.messages,
            row.workers,
            row.unread
        ));
    }
    for tombstone in &snapshot.tombstones {
        out.push_str(&format!(
            "tombstone {} base={} created={} dropped_at={}\n",
            tombstone.name, tombstone.base, tombstone.created, tombstone.dropped_at
        ));
    }
    out
}

fn assert_golden(file: &str, actual: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(file);
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        fs::write(&path, actual).unwrap();
        return;
    }
    let expected = fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(expected, actual, "golden {} differs", path.display());
}

#[test]
fn thread_rows_golden() {
    let root = seeded_store();
    let snapshot = thread_rows(root.path()).unwrap();
    assert_golden("thread_rows.txt", &rendered(&snapshot));
}

#[test]
fn a_thread_row_does_not_count_an_exited_worker() {
    let root = seeded_store();
    let thread = name("lint-sweep");
    let store = canonical_store(thread_dir(root.path(), &thread));
    let exited = gone_path(&store, "A");
    fs::create_dir_all(store.join(OPENCODE_OWNER_DIR)).unwrap();
    fs::create_dir_all(exited.parent().unwrap()).unwrap();
    fs::write(store.join(OPENCODE_OWNER_DIR).join("A"), "").unwrap();
    fs::write(store.join(OPENCODE_OWNER_DIR).join("B"), "").unwrap();
    fs::write(exited, "left").unwrap();
    let row = row_of(root.path(), "", &thread, &meta(2, "2026-01-02T00:00:00Z")).unwrap();
    assert_eq!(row.workers, 1);
}

#[test]
fn a_store_with_no_threads_gives_an_empty_snapshot() {
    let root = tempfile::tempdir().unwrap();
    let snapshot = thread_rows(&root.path().join("missing")).unwrap();
    assert_eq!(snapshot.head_messages, 0);
    assert!(snapshot.rows.is_empty());
    assert!(snapshot.tombstones.is_empty());
}

#[test]
fn running_workers_in_keeps_only_the_sessions_tagged_with_that_store() {
    let mine = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let listing = format!(
        "ralph-a\t{}\tA\nralph-b\t{}\tB\nralph-c\t{}\tC\n",
        mine.path().display(),
        other.path().display(),
        mine.path().display(),
    );
    let ids = |dir: &Path| -> Vec<String> {
        running_workers_in(&listing, dir)
            .into_iter()
            .map(|entry| entry.id().to_string())
            .collect()
    };
    assert_eq!(ids(mine.path()), ["A", "C"]);
    assert_eq!(ids(other.path()), ["B"]);
    assert!(ids(tempfile::tempdir().unwrap().path()).is_empty());
}

#[test]
fn mark_of_copies_closed_and_auto_from_the_meta() {
    let mut closed = meta(1, "2026-01-01T00:00:00Z");
    closed.closed = true;
    closed.auto = Some(AutoMode::Drop);
    assert_eq!(
        mark_of(&closed),
        ThreadMark {
            closed: true,
            auto: Some(AutoMode::Drop)
        }
    );
    assert_eq!(
        mark_of(&meta(1, "2026-01-01T00:00:00Z")),
        ThreadMark::default()
    );
}
