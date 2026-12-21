use crate::list_rows::scopes;
use crate::subprocess::probe_agent;
use ralph_core::chat_memory::parse_log;
use ralph_core::worker::{
    activity_path, agent_pid_path, blocked_path, decode_spawn_record, gone_path,
    observed_agent_record, spawn_record_path, unreported_path, waiting_path, working_path,
    ActivityMark, ActivityState, AgentPidRecord, AgentProcess, ChildState, ExitMark, HarnessId,
    Ownership, WorkerId, AGY_OWNER_DIR, CLAUDE_OWNER_DIR, CODEX_OWNER_DIR, CURSOR_OWNER_DIR,
    OPENCODE_OWNER_DIR,
};
use ralph_core::workers_view::{group_reports, ReportLine, WorkerFacts, WorkerThread};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;

const OWNER_DIRS: [(HarnessId, &str); 5] = [
    (HarnessId::Agy, AGY_OWNER_DIR),
    (HarnessId::Cursor, CURSOR_OWNER_DIR),
    (HarnessId::Claude, CLAUDE_OWNER_DIR),
    (HarnessId::Codex, CODEX_OWNER_DIR),
    (HarnessId::Opencode, OPENCODE_OWNER_DIR),
];

fn is_file(store: &Path, path: &Path) -> bool {
    let Ok(below) = path.strip_prefix(store) else {
        return false;
    };
    let mut current = store.to_path_buf();
    below.components().all(|part| {
        current.push(part);
        fs::symlink_metadata(&current).is_ok_and(|meta| !meta.file_type().is_symlink())
    }) && fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && single_link(&meta))
}

#[cfg(unix)]
fn single_link(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.nlink() == 1
}

#[cfg(not(unix))]
fn single_link(_: &fs::Metadata) -> bool {
    true
}

struct ScopeReader<'a> {
    root: &'a Path,
    store: &'a Path,
}

impl ScopeReader<'_> {
    fn is_file(&self, path: &Path) -> bool {
        is_file(self.root, path)
    }

    fn read(&self, path: &Path) -> Option<String> {
        self.is_file(path).then(|| fs::read_to_string(path).ok())?
    }

    fn ticket_of(&self, id: &str) -> Option<String> {
        decode_spawn_record(&self.read(&spawn_record_path(self.store, id))?)?.ticket
    }

    fn activity_of(&self, id: &str) -> Option<ActivityState> {
        let working = self.is_file(&working_path(self.store, id));
        ActivityMark::parse(&self.read(&activity_path(self.store, id))?)
            .map(|mark| mark.with_working(working).state)
    }

    fn is_exited(&self, harness: HarnessId, dir: &str, id: &str) -> bool {
        if WorkerId::parse(id).is_err() {
            return false;
        }
        let exit = self
            .read(&gone_path(self.store, id))
            .map(|text| ExitMark::parse(&text).scope);
        let owner = (harness != HarnessId::Opencode)
            .then(|| self.read(&self.store.join(dir).join(id)))
            .flatten();
        let pid = self.read(&agent_pid_path(self.store, id));
        let process = match observed_agent_record(owner.as_deref(), pid.as_deref()) {
            AgentPidRecord::Recorded { pid, started } => probe_agent(pid, started),
            AgentPidRecord::Cleared => AgentProcess::Unknown,
        };
        ChildState::observed(Ownership::Held, exit.as_ref(), process) == ChildState::Exited
    }

    fn last_reports(&self) -> HashMap<String, ReportLine> {
        let path = self.store.join("log.jsonl");
        let Some(bytes) = self.is_file(&path).then(|| fs::read(path).ok()).flatten() else {
            return HashMap::new();
        };
        let (entries, _) = parse_log(&bytes);
        group_reports(&entries, &[])
            .into_iter()
            .filter_map(|(id, reports)| reports.into_iter().next().map(|report| (id, report)))
            .collect()
    }
}

fn scope_facts(root: &Path, store: &Path, thread: &WorkerThread) -> io::Result<Vec<WorkerFacts>> {
    let reader = ScopeReader { root, store };
    let mut owners = Vec::new();
    for (harness, dir) in OWNER_DIRS {
        let path = store.join(dir);
        let mut current = root.to_path_buf();
        let mut safe = true;
        let Ok(below) = path.strip_prefix(root) else {
            continue;
        };
        for part in below.components() {
            current.push(part);
            match fs::symlink_metadata(&current) {
                Ok(meta) if meta.is_dir() => {}
                Ok(_) => {
                    safe = false;
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    safe = false;
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        if !safe {
            continue;
        }
        let mut ids = Vec::new();
        for entry in fs::read_dir(&path)? {
            let id = entry?.file_name().to_string_lossy().into_owned();
            if !id.starts_with('.') && reader.is_file(&path.join(&id)) {
                ids.push(id);
            }
        }
        ids.sort();
        owners.extend(ids.into_iter().map(|id| (harness, dir, id)));
    }
    if owners.is_empty() {
        return Ok(Vec::new());
    }
    let reports = reader.last_reports();
    Ok(owners
        .into_iter()
        .map(|(harness, dir, id)| WorkerFacts {
            harness: harness.as_str().to_string(),
            thread: thread.clone(),
            blocked: reader.read(&blocked_path(store, &id)),
            waiting: reader.is_file(&waiting_path(store, &id)),
            unreported: reader.is_file(&unreported_path(store, &id)),
            gone: reader.is_exited(harness, dir, &id),
            activity: reader.activity_of(&id),
            ticket: reader.ticket_of(&id),
            last_report: reports.get(&id).cloned(),
            id,
        })
        .collect())
}

pub fn worker_facts(root: &Path) -> io::Result<Vec<WorkerFacts>> {
    let mut found = Vec::new();
    for (store, thread) in scopes(root)? {
        found.extend(scope_facts(root, &store, &thread)?);
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_memory::{encode_entry, NewEntry, Role};
    use ralph_core::worker::{
        activity_path, blocked_path, encode_spawn_record, gone_path, spawn_record_path,
        unreported_path, waiting_path, ActivityState, ExitMark, Notice, Scope, SpawnRecord,
        AGY_OWNER_DIR, CLAUDE_OWNER_DIR, CODEX_OWNER_DIR, CURSOR_OWNER_DIR, OPENCODE_OWNER_DIR,
    };
    use std::fs;
    use std::path::Path;

    fn touch(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn owner(store: &Path, dir: &str, id: &str) {
        touch(&store.join(dir).join(id), "");
    }

    fn find<'a>(facts: &'a [WorkerFacts], id: &str) -> &'a WorkerFacts {
        facts.iter().find(|facts| facts.id == id).unwrap()
    }

    #[test]
    fn an_empty_store_has_no_workers() {
        let store = tempfile::tempdir().unwrap();
        assert!(worker_facts(store.path()).unwrap().is_empty());
    }

    #[test]
    fn thread_owners_are_collected() {
        let store = tempfile::tempdir().unwrap();
        let thread = store.path().join("threads/t1");
        touch(&thread.join("thread.json"), r#"{"base":0,"created":"t"}"#);
        owner(&thread, CLAUDE_OWNER_DIR, "same");
        assert_eq!(worker_facts(store.path()).unwrap().len(), 1);
    }

    #[test]
    fn retained_threads_and_duplicate_harnesses_keep_reports() {
        let store = tempfile::tempdir().unwrap();
        for (id, extra) in [
            ("open", ""),
            ("closed", r#", "closed":true"#),
            ("parked", r#", "parked":{"at":"t"}"#),
            ("merged", r#", "merged":{"at":"t","digest":"d"}"#),
        ] {
            let dir = store.path().join("threads").join(id);
            touch(
                &dir.join("thread.json"),
                &format!(r#"{{"base":0,"created":"t"{extra}}}"#),
            );
            owner(&dir, CLAUDE_OWNER_DIR, "same");
            owner(&dir, CODEX_OWNER_DIR, "same");
            let log = encode_entry(&NewEntry {
                role: Role::Worker,
                at: "2026-01-01T00:00:00Z".into(),
                text: "[worker same · done]\nbody".into(),
            })
            .unwrap();
            touch(&dir.join("log.jsonl"), &log);
        }
        let facts = worker_facts(store.path()).unwrap();
        assert_eq!(facts.len(), 8);
        assert!(facts.iter().all(|f| f.last_report.is_some()));
    }

    #[cfg(unix)]
    #[test]
    fn unsafe_thread_paths_do_not_supply_workers_markers_or_reports() {
        use std::os::unix::fs::symlink;
        let store = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let dir = store.path().join("threads/t1");
        touch(&dir.join("thread.json"), r#"{"base":0,"created":"t"}"#);
        owner(&dir, CLAUDE_OWNER_DIR, "real");
        owner(outside.path(), ".", "foreign");
        symlink(outside.path(), dir.join(CODEX_OWNER_DIR)).unwrap();
        symlink(outside.path(), dir.join("blocked")).unwrap();
        touch(&outside.path().join("real"), r#"{"request_id":"r1"}"#);
        let log = encode_entry(&NewEntry {
            role: Role::Worker,
            at: "2026-01-01T00:00:00Z".into(),
            text: "[worker real · done]\nbody".into(),
        })
        .unwrap();
        touch(&outside.path().join("log"), &log);
        symlink(outside.path().join("log"), dir.join("log.jsonl")).unwrap();
        let facts = worker_facts(store.path()).unwrap();
        assert_eq!(facts.len(), 1);
        assert!(facts[0].blocked.is_none() && facts[0].last_report.is_none());
    }

    #[test]
    fn workers_come_from_every_owner_directory_with_their_harness() {
        let store = tempfile::tempdir().unwrap();
        owner(store.path(), AGY_OWNER_DIR, "a1");
        owner(store.path(), CURSOR_OWNER_DIR, "c1");
        owner(store.path(), CLAUDE_OWNER_DIR, "k1");
        owner(store.path(), CODEX_OWNER_DIR, "x1");
        owner(store.path(), OPENCODE_OWNER_DIR, "o1");
        owner(store.path(), OPENCODE_OWNER_DIR, ".hidden");
        let facts = worker_facts(store.path()).unwrap();
        let found: Vec<(&str, &str)> = facts
            .iter()
            .map(|facts| (facts.id.as_str(), facts.harness.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                ("a1", "agy"),
                ("c1", "cursor"),
                ("k1", "claude"),
                ("x1", "codex"),
                ("o1", "opencode"),
            ]
        );
    }

    #[test]
    fn markers_and_activity_are_read_with_the_core_paths() {
        let store = tempfile::tempdir().unwrap();
        let root = store.path();
        for id in ["b", "w", "u", "g", "f", "plain"] {
            owner(root, CLAUDE_OWNER_DIR, id);
        }
        touch(&blocked_path(root, "b"), r#"{"request_id":"r1"}"#);
        touch(&waiting_path(root, "w"), "");
        touch(&unreported_path(root, "u"), "");
        touch(&gone_path(root, "g"), "left");
        touch(&activity_path(root, "f"), "7 failed");
        let facts = worker_facts(root).unwrap();
        assert_eq!(
            find(&facts, "b").blocked.as_deref(),
            Some(r#"{"request_id":"r1"}"#)
        );
        assert!(find(&facts, "w").waiting);
        assert!(find(&facts, "u").unreported);
        assert!(find(&facts, "g").gone);
        assert_eq!(find(&facts, "f").activity, Some(ActivityState::Failed));
        let plain = find(&facts, "plain");
        assert!(plain.blocked.is_none() && !plain.waiting && !plain.unreported && !plain.gone);
        assert!(plain.activity.is_none());
    }

    #[test]
    fn an_idle_worker_with_a_working_marker_is_background() {
        let store = tempfile::tempdir().unwrap();
        let root = store.path();
        owner(root, CLAUDE_OWNER_DIR, "w");
        touch(&activity_path(root, "w"), "7 idle");
        touch(&ralph_core::worker::working_path(root, "w"), "");
        let facts = worker_facts(root).unwrap();
        assert_eq!(find(&facts, "w").activity, Some(ActivityState::Background));
    }

    #[test]
    fn a_server_exit_mark_does_not_end_the_worker() {
        let store = tempfile::tempdir().unwrap();
        let root = store.path();
        owner(root, OPENCODE_OWNER_DIR, "o");
        let mark = ExitMark {
            scope: Scope::Server("pid 7".to_string()),
            reason: "server exited".to_string(),
            notice: Notice::Pending,
        };
        touch(&gone_path(root, "o"), &mark.render());
        assert!(!find(&worker_facts(root).unwrap(), "o").gone);
    }

    #[test]
    fn the_ticket_comes_from_the_spawn_record_and_a_bad_record_is_none() {
        let store = tempfile::tempdir().unwrap();
        let root = store.path();
        owner(root, CLAUDE_OWNER_DIR, "t");
        owner(root, CLAUDE_OWNER_DIR, "bad");
        owner(root, CLAUDE_OWNER_DIR, "none");
        let record = SpawnRecord {
            ticket: Some("GUZ-9".to_string()),
            placement: ralph_core::worker::SpawnPlacement::Lane {
                repo: "/Users/alice/repo".into(),
                lane: "/Users/alice/lane".into(),
            },
            ..SpawnRecord::default()
        };
        touch(
            &spawn_record_path(root, "t"),
            &encode_spawn_record(&record).unwrap(),
        );
        touch(&spawn_record_path(root, "bad"), "{not json");
        let facts = worker_facts(root).unwrap();
        assert_eq!(find(&facts, "t").ticket.as_deref(), Some("GUZ-9"));
        assert!(find(&facts, "bad").ticket.is_none());
        assert!(find(&facts, "none").ticket.is_none());
    }

    #[test]
    fn the_last_report_is_the_newest_logged_one_for_that_worker() {
        let store = tempfile::tempdir().unwrap();
        let root = store.path();
        owner(root, CLAUDE_OWNER_DIR, "A");
        owner(root, CLAUDE_OWNER_DIR, "B");
        let entry = |at: &str, text: &str| {
            encode_entry(&NewEntry {
                role: Role::Worker,
                at: at.to_string(),
                text: text.to_string(),
            })
            .unwrap()
        };
        let log = [
            entry("2026-01-01T00:00:00Z", "[worker A · question]\nwhy"),
            entry("2026-01-01T00:05:00Z", "[worker A · done]\nfinished"),
        ]
        .concat();
        touch(&root.join("log.jsonl"), &log);
        let facts = worker_facts(root).unwrap();
        let last = find(&facts, "A").last_report.clone().unwrap();
        assert_eq!(
            (last.status.as_str(), last.at.as_str()),
            ("done", "2026-01-01T00:05:00Z")
        );
        assert!(find(&facts, "B").last_report.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_never_followed() {
        use std::os::unix::fs::symlink;
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("outside");
        let record = SpawnRecord {
            ticket: Some("GUZ-9".to_string()),
            ..SpawnRecord::default()
        };
        touch(&target, &encode_spawn_record(&record).unwrap());
        let store = tempfile::tempdir().unwrap();
        let root = store.path();
        let link = |path: &Path| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            symlink(&target, path).unwrap();
        };
        link(&root.join(CLAUDE_OWNER_DIR).join("linked"));
        owner(root, CLAUDE_OWNER_DIR, "real");
        link(&spawn_record_path(root, "real"));
        link(&blocked_path(root, "real"));
        link(&activity_path(root, "real"));
        link(&waiting_path(root, "real"));
        link(&unreported_path(root, "real"));
        link(&gone_path(root, "real"));
        let facts = worker_facts(root).unwrap();
        assert_eq!(facts.len(), 1, "{facts:?}");
        let real = find(&facts, "real");
        assert!(real.ticket.is_none());
        assert!(real.blocked.is_none() && real.activity.is_none());
        assert!(!real.waiting && !real.unreported && !real.gone);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_directory_in_the_store_is_never_followed() {
        use std::os::unix::fs::symlink;
        let outside = tempfile::tempdir().unwrap();
        owner(outside.path(), ".", "stranger");
        let record = SpawnRecord {
            ticket: Some("GUZ-9".to_string()),
            ..SpawnRecord::default()
        };
        touch(
            &outside.path().join("real"),
            &encode_spawn_record(&record).unwrap(),
        );
        let store = tempfile::tempdir().unwrap();
        let root = store.path();
        symlink(outside.path(), root.join(CLAUDE_OWNER_DIR)).unwrap();
        owner(root, CODEX_OWNER_DIR, "real");
        let spawn_dir = spawn_record_path(root, "real")
            .parent()
            .unwrap()
            .to_path_buf();
        symlink(outside.path(), &spawn_dir).unwrap();
        let blocked_dir = blocked_path(root, "real").parent().unwrap().to_path_buf();
        symlink(outside.path(), &blocked_dir).unwrap();
        let facts = worker_facts(root).unwrap();
        let ids: Vec<&str> = facts.iter().map(|facts| facts.id.as_str()).collect();
        assert_eq!(ids, ["real"], "{facts:?}");
        assert!(find(&facts, "real").ticket.is_none());
        assert!(find(&facts, "real").blocked.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_log_gives_no_report() {
        use std::os::unix::fs::symlink;
        let outside = tempfile::tempdir().unwrap();
        let log = encode_entry(&NewEntry {
            role: Role::Worker,
            at: "2026-01-01T00:05:00Z".to_string(),
            text: "[worker A · done]\nfinished".to_string(),
        })
        .unwrap();
        touch(&outside.path().join("log.jsonl"), &log);
        let store = tempfile::tempdir().unwrap();
        owner(store.path(), CLAUDE_OWNER_DIR, "A");
        symlink(
            outside.path().join("log.jsonl"),
            store.path().join("log.jsonl"),
        )
        .unwrap();
        let facts = worker_facts(store.path()).unwrap();
        assert!(find(&facts, "A").last_report.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_hard_linked_marker_is_not_read() {
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("private");
        touch(&target, "private text");
        let store = tempfile::tempdir().unwrap();
        let root = store.path();
        owner(root, CLAUDE_OWNER_DIR, "real");
        fs::create_dir_all(blocked_path(root, "real").parent().unwrap()).unwrap();
        fs::hard_link(&target, blocked_path(root, "real")).unwrap();
        let facts = worker_facts(root).unwrap();
        assert!(find(&facts, "real").blocked.is_none());
    }

    #[test]
    fn worker_facts_marks_dead_unmarked_owner_and_pid_workers_gone() {
        let store = tempfile::tempdir().unwrap();
        let root = store.path();
        let dead = 2_147_483_646u32;
        let reused = std::process::id();
        for (dir, id) in [
            (AGY_OWNER_DIR, "a1"),
            (CURSOR_OWNER_DIR, "c1"),
            (CLAUDE_OWNER_DIR, "k1"),
            (CODEX_OWNER_DIR, "x1"),
        ] {
            touch(
                &root.join(dir).join(id),
                &format!(r#"{{"chat_pid":1,"chat_start":"x","group":{dead},"group_start":"y"}}"#),
            );
            let reused_id = format!("{id}-reused");
            touch(
                &root.join(dir).join(&reused_id),
                &format!(
                    r#"{{"chat_pid":1,"chat_start":"x","group":{reused},"group_start":"y","agent_start":1}}"#
                ),
            );
        }
        touch(
            &root.join(CURSOR_OWNER_DIR).join("cu-print"),
            r#"{"chat_pid":1,"chat_start":"x","group":1,"group_start":"x"}"#,
        );
        touch(
            &ralph_core::worker::agent_pid_path(root, "cu-print"),
            &dead.to_string(),
        );
        owner(root, OPENCODE_OWNER_DIR, "oc1");
        touch(
            &ralph_core::worker::agent_pid_path(root, "oc1"),
            &dead.to_string(),
        );
        owner(root, OPENCODE_OWNER_DIR, "oc-reused");
        touch(
            &ralph_core::worker::agent_pid_path(root, "oc-reused"),
            &format!("{reused} 1"),
        );
        let facts = worker_facts(root).unwrap();
        for id in [
            "a1",
            "a1-reused",
            "c1",
            "c1-reused",
            "k1",
            "k1-reused",
            "x1",
            "x1-reused",
            "cu-print",
            "oc1",
            "oc-reused",
        ] {
            assert!(find(&facts, id).gone, "{id} should be gone");
        }
    }

    #[cfg(unix)]
    #[test]
    fn worker_facts_ignores_symlinked_and_hard_linked_agent_pid() {
        use std::os::unix::fs::symlink;
        let outside = tempfile::tempdir().unwrap();
        let dead_file = outside.path().join("dead-pid");
        touch(&dead_file, "2147483646");
        let store = tempfile::tempdir().unwrap();
        let root = store.path();
        owner(root, OPENCODE_OWNER_DIR, "sym");
        owner(root, OPENCODE_OWNER_DIR, "hard");
        let sym_path = ralph_core::worker::agent_pid_path(root, "sym");
        let hard_path = ralph_core::worker::agent_pid_path(root, "hard");
        fs::create_dir_all(sym_path.parent().unwrap()).unwrap();
        symlink(&dead_file, &sym_path).unwrap();
        fs::hard_link(&dead_file, &hard_path).unwrap();
        let facts = worker_facts(root).unwrap();
        assert!(!find(&facts, "sym").gone);
        assert!(!find(&facts, "hard").gone);
    }

    #[test]
    fn worker_facts_keeps_server_exit_mark_and_unparsed_id_not_gone() {
        let store = tempfile::tempdir().unwrap();
        let root = store.path();
        owner(root, OPENCODE_OWNER_DIR, "oc");
        touch(
            &ralph_core::worker::agent_pid_path(root, "oc"),
            "2147483646",
        );
        let mark = ExitMark {
            scope: Scope::Server("pid 7".to_string()),
            reason: "server exited".to_string(),
            notice: Notice::Pending,
        };
        touch(&gone_path(root, "oc"), &mark.render());
        touch(
            &root.join(CLAUDE_OWNER_DIR).join("bad_id"),
            r#"{"chat_pid":1,"chat_start":"x","group":2147483646,"group_start":"y"}"#,
        );
        touch(
            &ralph_core::worker::agent_pid_path(root, "bad_id"),
            "2147483646",
        );
        let facts = worker_facts(root).unwrap();
        assert!(!find(&facts, "oc").gone);
        assert!(!find(&facts, "bad_id").gone);
    }
}
