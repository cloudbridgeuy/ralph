use crate::chat_status::{Listed, RawId};
use crate::chat_thread::{merged_line, saved_records, unknown_thread_line, ThreadId};
use crate::worker::{OwnerFacts, WorkerId};
use std::fmt::Display;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreOwner {
    pub entry: Listed,
    pub facts: OwnerFacts,
}

pub fn counted_owners(listed: &[Listed], owners: Vec<StoreOwner>) -> Vec<Listed> {
    let foreign = owners
        .into_iter()
        .filter(|owner| owner.facts.chat_alive || owner.facts.group_alive)
        .map(|owner| owner.entry)
        .filter(|entry| {
            !listed
                .iter()
                .any(|known| known.id() == entry.id() && known.harness() == entry.harness())
        });
    let mut counted: Vec<Listed> = listed.iter().cloned().chain(foreign).collect();
    counted.sort_by(|a, b| a.id().cmp(b.id()));
    counted
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guarded {
    Drop,
    Merge,
    Park,
}

#[derive(Debug, Clone, Copy)]
pub struct Live<'a> {
    pub workers: &'a [Listed],
    pub records: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropRefused {
    InUse {
        pid: Option<u32>,
    },
    Workers(Vec<WorkerId>),
    Unparsed {
        workers: Vec<WorkerId>,
        raw: Vec<RawId>,
    },
    UnknownThread(ThreadId),
    Merged(ThreadId),
    Io(String),
}

impl DropRefused {
    pub fn line(&self, name: &impl Display) -> String {
        match self {
            Self::InUse { pid } => {
                let by = pid.map(|pid| format!(" by pid {pid}")).unwrap_or_default();
                format!("thread {name} is in use{by}; close its chat first.")
            }
            Self::Workers(workers) => {
                let ids = workers.iter().map(WorkerId::as_str).collect();
                holding_line(name, Guarded::Drop, ids)
            }
            Self::Unparsed { workers, raw } => {
                let mut ids: Vec<&str> = workers
                    .iter()
                    .map(WorkerId::as_str)
                    .chain(raw.iter().map(RawId::as_str))
                    .collect();
                ids.sort_unstable();
                holding_line(name, Guarded::Drop, ids)
            }
            Self::UnknownThread(thread) => unknown_thread_line(thread),
            Self::Merged(_) => merged_line(name),
            Self::Io(text) => text.clone(),
        }
    }
}

pub fn drop_guard(listed: &[Listed]) -> Result<(), DropRefused> {
    let mut workers = Vec::new();
    let mut raw = Vec::new();
    for entry in holding(Guarded::Drop, listed) {
        match entry {
            Listed::Worker(worker) => workers.push(worker.id.clone()),
            Listed::Unparsed { raw: text, .. } => raw.push(text.clone()),
        }
    }
    match (workers.is_empty(), raw.is_empty()) {
        (true, true) => Ok(()),
        (false, true) => Err(DropRefused::Workers(workers)),
        (_, false) => Err(DropRefused::Unparsed { workers, raw }),
    }
}

pub fn close_guard(listed: &[Listed]) -> Result<(), DropRefused> {
    let live: Vec<Listed> = listed.iter().filter(|e| e.is_live()).cloned().collect();
    drop_guard(&live)
}

fn holding(verb: Guarded, workers: &[Listed]) -> Vec<&Listed> {
    workers
        .iter()
        .filter(|entry| verb == Guarded::Drop || entry.is_live())
        .collect()
}

fn holding_line(name: &impl Display, verb: Guarded, ids: Vec<&str>) -> String {
    let noun = match verb {
        Guarded::Drop => "workers",
        Guarded::Merge | Guarded::Park => "running workers",
    };
    format!(
        "thread {name} has {noun} ({}); close them from thread {name}'s chat first.",
        ids.join(", ")
    )
}

pub fn guard_check(name: &impl Display, verb: Guarded, live: Live) -> Result<(), String> {
    let held = holding(verb, live.workers);
    if !held.is_empty() {
        let ids = held.iter().map(|entry| entry.id()).collect();
        return Err(holding_line(name, verb, ids));
    }
    if verb == Guarded::Merge && live.records > 0 {
        let them = if live.records == 1 { "it" } else { "them" };
        return Err(format!(
            "thread {name} has {}; stop {them} from thread {name}'s chat before merging.",
            saved_records(live.records)
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_status::{live_ids, store_workers, RunningWorker};
    use crate::chat_switch::switch_blockers;
    use crate::worker::{ChildState, HarnessId, WorkerId};

    #[test]
    fn live_ids_drops_an_exited_child() {
        let worker = |id: &str, child| RunningWorker {
            child,
            ..RunningWorker::headless(WorkerId::parse(id).unwrap(), HarnessId::Claude)
        };
        let workers = [
            worker("alive", ChildState::Alive),
            worker("exited", ChildState::Exited),
            worker("unseen", ChildState::NotSeen),
        ];
        let live = live_ids(&workers.map(Listed::Worker));
        let ids: Vec<&str> = live.iter().map(WorkerId::as_str).collect();
        assert_eq!(ids, ["alive", "unseen"]);
    }

    #[test]
    fn the_gates_refuse_for_a_live_worker_whose_id_does_not_parse() {
        let workers = [Listed::headless("bad_id", HarnessId::Claude)];
        assert!(live_ids(&workers).is_empty());
        assert_eq!(
            switch_blockers(&workers, &[]),
            Err("workers are running (bad_id); close them before you switch.".to_string())
        );
        let auth = ThreadId::parse("auth").unwrap();
        for verb in [Guarded::Drop, Guarded::Merge, Guarded::Park] {
            let live = Live {
                workers: &workers,
                records: 0,
            };
            let refusal = guard_check(&auth, verb, live).map_err(|text| text.contains("(bad_id)"));
            assert_eq!(refusal, Err(true), "{verb:?}");
        }
    }

    #[test]
    fn a_session_with_an_invalid_id_tag_is_listed_as_unparsed() {
        let listed = store_workers("ralph-p-x\t/s\tbad_id\n", "/s");
        assert_eq!(listed, [Listed::headless("bad_id", HarnessId::ClaudeTmux)]);
    }

    fn owner(id: &str, chat_alive: bool, group_alive: bool) -> StoreOwner {
        StoreOwner {
            entry: Listed::headless(id, HarnessId::Claude),
            facts: OwnerFacts {
                chat_alive,
                group_alive,
                mine: false,
            },
        }
    }

    #[test]
    fn a_foreign_owner_with_a_live_agent_is_counted() {
        let listed = [Listed::headless("a", HarnessId::Claude)];
        let owners = vec![
            owner("w", false, true),
            owner("bad_id", true, false),
            owner("a", true, true),
        ];
        let counted = counted_owners(&listed, owners);
        let ids: Vec<&str> = counted.iter().map(Listed::id).collect();
        assert_eq!(ids, ["a", "bad_id", "w"]);
    }

    #[test]
    fn a_dead_owner_is_not_counted() {
        assert!(counted_owners(&[], vec![owner("w", false, false)]).is_empty());
    }

    #[test]
    fn close_guard_names_only_the_live_workers() {
        let exited = RunningWorker {
            child: ChildState::Exited,
            ..RunningWorker::headless(WorkerId::parse("gone").unwrap(), HarnessId::Claude)
        };
        let listed = [
            Listed::Worker(exited),
            Listed::headless("w1", HarnessId::Claude),
        ];
        assert_eq!(
            close_guard(&listed),
            Err(DropRefused::Workers(vec![WorkerId::parse("w1").unwrap()]))
        );
    }

    #[test]
    fn workers_guard_every_verb_and_saved_records_guard_only_merge() {
        let auth = ThreadId::parse("auth").unwrap();
        let exited = RunningWorker {
            child: ChildState::Exited,
            ..RunningWorker::headless(WorkerId::parse("gone").unwrap(), HarnessId::Claude)
        };
        let live_worker =
            |id| RunningWorker::headless(WorkerId::parse(id).unwrap(), HarnessId::Claude);
        let workers = [exited.clone(), live_worker("w1"), live_worker("w2")].map(Listed::Worker);
        let ended = [Listed::Worker(exited)];
        let idle = Live {
            workers: &ended,
            records: 0,
        };
        let busy = Live {
            workers: &workers,
            records: 0,
        };
        for verb in [Guarded::Merge, Guarded::Park] {
            assert!(guard_check(&auth, verb, idle).is_ok());
            assert_eq!(
                guard_check(&auth, verb, busy).unwrap_err(),
                "thread auth has running workers (w1, w2); close them from thread auth's chat first."
            );
        }
        for (live, ids) in [(idle, "gone"), (busy, "gone, w1, w2")] {
            assert_eq!(
                guard_check(&auth, Guarded::Drop, live),
                Err(format!(
                    "thread auth has workers ({ids}); close them from thread auth's chat first."
                ))
            );
        }
        let saved = |records| Live {
            workers: &[],
            records,
        };
        assert!(guard_check(&auth, Guarded::Drop, saved(3)).is_ok());
        assert!(guard_check(&auth, Guarded::Park, saved(3)).is_ok());
        assert_eq!(
            guard_check(&auth, Guarded::Merge, saved(1)).unwrap_err(),
            "thread auth has 1 saved watch or schedule; stop it from thread auth's chat before merging."
        );
        assert_eq!(
            guard_check(&auth, Guarded::Merge, saved(2)).unwrap_err(),
            "thread auth has 2 saved watches or schedules; stop them from thread auth's chat before merging."
        );
    }
}
