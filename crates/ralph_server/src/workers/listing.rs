use super::exit_scope;
use crate::cursor_owner::owner_facts;
use crate::opencode_worker::entry_ids;
use crate::subprocess::probe_agent;
use ralph_core::chat_status::{Listed, RunningWorker};
use ralph_core::chat_thread::StoreOwner;
use ralph_core::worker::{
    AgentProcess, ChildState, HarnessId, OwnerRecord, Ownership, AGY_OWNER_DIR, CLAUDE_OWNER_DIR,
    CODEX_OWNER_DIR, CURSOR_OWNER_DIR,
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
    probe: impl Fn(u32) -> AgentProcess,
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
    probe: impl Fn(u32) -> AgentProcess,
) -> AgentProcess {
    OWNER_DIRS
        .iter()
        .find(|(harness, _)| *harness == worker.kind)
        .and_then(|(_, dir)| fs::read_to_string(store_dir.join(dir).join(worker.id.as_str())).ok())
        .and_then(|text| OwnerRecord::parse(&text))
        .and_then(|record| record.agent_pid())
        .map_or(AgentProcess::Unknown, probe)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::worker::OPENCODE_OWNER_DIR;

    fn live(harness: HarnessId, dir: &str, group: u32, process: AgentProcess) -> bool {
        let store = tempfile::tempdir().unwrap();
        let owners = store.path().join(dir);
        fs::create_dir_all(&owners).unwrap();
        let record =
            format!(r#"{{"chat_pid":1,"chat_start":"x","group":{group},"group_start":"y"}}"#);
        fs::write(owners.join("guz-1"), record).unwrap();
        let mut entry = Listed::headless("guz-1", harness);
        observe_exit(store.path(), &mut entry, |_| process);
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
    fn a_worker_without_a_child_pid_is_never_probed_dead() {
        for (harness, dir) in OWNER_DIRS {
            assert!(live(harness, dir, 1, AgentProcess::Dead), "{harness:?}");
        }
        let (harness, dir) = (HarnessId::Opencode, OPENCODE_OWNER_DIR);
        assert!(live(harness, dir, 2, AgentProcess::Dead));
    }
}
