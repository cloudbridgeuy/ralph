use super::exit_scope;
use crate::agent_pid::AgentPidFile;
use crate::cursor_owner::owner_facts;
use crate::opencode_worker::entry_ids;
use crate::subprocess::probe_agent;
use ralph_core::chat_status::{Listed, RunningWorker};
use ralph_core::chat_thread::StoreOwner;
use ralph_core::worker::{
    AgentPid, AgentPidRecord, AgentProcess, ChildState, HarnessId, OwnerRecord, Ownership,
    ProcessStart, AGY_OWNER_DIR, CLAUDE_OWNER_DIR, CODEX_OWNER_DIR, CURSOR_OWNER_DIR,
};
use std::fs;
use std::path::Path;

const OWNER_DIRS: [(HarnessId, &str); 4] = [
    (HarnessId::Agy, AGY_OWNER_DIR),
    (HarnessId::Cursor, CURSOR_OWNER_DIR),
    (HarnessId::Codex, CODEX_OWNER_DIR),
    (HarnessId::Claude, CLAUDE_OWNER_DIR),
];

pub fn store_owners(store_dir: &Path) -> Vec<StoreOwner> {
    OWNER_DIRS
        .iter()
        .flat_map(|&(harness, dir)| {
            entry_ids(store_dir, dir)
                .into_iter()
                .filter_map(move |name| {
                    let (_, facts) = owner_facts(&store_dir.join(dir).join(&name))?;
                    let mut entry = Listed::headless(&name, harness);
                    observe_exit(store_dir, &mut entry, probe_agent);
                    Some(StoreOwner { entry, facts })
                })
        })
        .collect()
}

pub(crate) fn observe_exit(
    store_dir: &Path,
    entry: &mut Listed,
    probe: impl Fn(AgentPid, Option<ProcessStart>) -> AgentProcess,
) {
    if let Some(worker) = entry
        .worker_mut()
        .filter(|worker| worker.kind != HarnessId::ClaudeTmux)
    {
        let exit = exit_scope(store_dir, worker.id.as_str());
        let process = agent_process(store_dir, worker, probe);
        worker.child = ChildState::observed(Ownership::Held, exit.as_ref(), process);
    }
}

fn agent_process(
    store_dir: &Path,
    worker: &RunningWorker,
    probe: impl Fn(AgentPid, Option<ProcessStart>) -> AgentProcess,
) -> AgentProcess {
    match agent_record(store_dir, worker) {
        AgentPidRecord::Recorded { pid, started } => probe(pid, started),
        AgentPidRecord::Cleared => AgentProcess::Unknown,
    }
}

fn agent_record(store_dir: &Path, worker: &RunningWorker) -> AgentPidRecord {
    let id = worker.id.as_str();
    let owned = OWNER_DIRS
        .iter()
        .find(|(harness, _)| *harness == worker.kind)
        .and_then(|(_, dir)| fs::read_to_string(store_dir.join(dir).join(id)).ok())
        .and_then(|text| OwnerRecord::parse(&text))
        .map(|record| record.agent_pid_record());
    match owned {
        Some(recorded @ AgentPidRecord::Recorded { .. }) => recorded,
        Some(AgentPidRecord::Cleared) | None => AgentPidFile::new(store_dir, id).read(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::worker::{gone_path, ExitMark, Notice, Scope, OPENCODE_OWNER_DIR};

    fn live(harness: HarnessId, dir: &str, group: u32, process: AgentProcess) -> bool {
        let store = tempfile::tempdir().unwrap();
        let owners = store.path().join(dir);
        fs::create_dir_all(&owners).unwrap();
        let record =
            format!(r#"{{"chat_pid":1,"chat_start":"x","group":{group},"group_start":"y"}}"#);
        fs::write(owners.join("guz-1"), record).unwrap();
        let mut entry = Listed::headless("guz-1", harness);
        observe_exit(store.path(), &mut entry, |_, _| process);
        entry.is_live()
    }

    #[test]
    fn a_dead_agent_without_a_gone_mark_reads_exited() {
        for (harness, dir) in OWNER_DIRS {
            assert!(!live(harness, dir, 2, AgentProcess::Dead), "{harness:?}");
        }
    }

    #[test]
    fn a_running_or_unknown_agent_stays_live() {
        for (harness, dir) in OWNER_DIRS {
            for process in [AgentProcess::Running, AgentProcess::Unknown] {
                assert!(live(harness, dir, 2, process), "{harness:?} {process:?}");
            }
        }
    }

    #[test]
    fn a_recorded_pid_decides_when_the_owner_holds_none() {
        let store = tempfile::tempdir().unwrap();
        for (path, text) in [
            (format!("{OPENCODE_OWNER_DIR}/oc"), String::new()),
            (
                format!("{CURSOR_OWNER_DIR}/cu"),
                r#"{"chat_pid":1,"chat_start":"x","group":1,"group_start":"x"}"#.to_string(),
            ),
        ] {
            let path = store.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let live = |id: &str, harness| {
            let mut entry = Listed::headless(id, harness);
            observe_exit(store.path(), &mut entry, probe_agent);
            entry.is_live()
        };
        for (id, harness) in [("cu", HarnessId::Cursor), ("oc", HarnessId::Opencode)] {
            assert!(live(id, harness), "{harness:?}");
            let record = store.path().join("agent-pid").join(id);
            fs::create_dir_all(record.parent().unwrap()).unwrap();
            fs::write(record, "2147483646").unwrap();
            assert!(!live(id, harness), "{harness:?}");
        }
        let mark = ExitMark {
            scope: Scope::Server("pid 7".to_string()),
            reason: "process exited".to_string(),
            notice: Notice::Pending,
        };
        let gone = gone_path(store.path(), "oc");
        fs::create_dir_all(gone.parent().unwrap()).unwrap();
        fs::write(gone, mark.render()).unwrap();
        assert!(live("oc", HarnessId::Opencode));
    }

    #[test]
    fn a_recorded_start_that_differs_reads_exited_from_either_record() {
        let pid = std::process::id();
        let live = |harness: HarnessId, path: String, text: String| {
            let store = tempfile::tempdir().unwrap();
            let path = store.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
            let mut entry = Listed::headless("guz-1", harness);
            observe_exit(store.path(), &mut entry, probe_agent);
            entry.is_live()
        };
        for (harness, dir) in OWNER_DIRS {
            let owner = format!(
                r#"{{"chat_pid":1,"chat_start":"x","group":{pid},"group_start":"y","agent_start":1}}"#
            );
            assert!(!live(harness, format!("{dir}/guz-1"), owner), "{harness:?}");
        }
        let harnesses = OWNER_DIRS.map(|(harness, _)| harness);
        for harness in harnesses.into_iter().chain([HarnessId::Opencode]) {
            let record = format!("{pid} 1");
            assert!(
                !live(harness, "agent-pid/guz-1".to_string(), record),
                "{harness:?}"
            );
        }
    }

    #[test]
    fn a_worker_without_a_child_pid_is_never_probed_dead() {
        for (harness, dir) in OWNER_DIRS {
            assert!(live(harness, dir, 1, AgentProcess::Dead), "{harness:?}");
        }
        let (harness, dir) = (HarnessId::Opencode, OPENCODE_OWNER_DIR);
        assert!(live(harness, dir, 2, AgentProcess::Dead));
    }
}
