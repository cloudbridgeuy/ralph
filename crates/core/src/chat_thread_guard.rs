use crate::chat_status::{live_ids, RunningWorker};
use crate::chat_thread::{saved_records, ThreadName};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guarded {
    Drop,
    Merge,
    Park,
}

#[derive(Debug, Clone, Copy)]
pub struct Live<'a> {
    pub workers: &'a [RunningWorker],
    pub records: usize,
}

pub fn guard_check(name: &ThreadName, verb: Guarded, live: Live) -> Result<(), String> {
    let running = live_ids(live.workers);
    if !running.is_empty() {
        return Err(format!(
            "thread {name} has running workers ({}); close them from thread {name}'s chat first.",
            running.join(", ")
        ));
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
    use crate::worker::{ChildState, HarnessId};

    #[test]
    fn workers_guard_every_verb_and_saved_records_guard_only_merge() {
        let auth = ThreadName::parse("auth").unwrap();
        let exited = RunningWorker {
            child: ChildState::Exited,
            ..RunningWorker::headless("gone", HarnessId::Claude)
        };
        let live_worker = |id| RunningWorker::headless(id, HarnessId::Claude);
        let workers = [exited.clone(), live_worker("w1"), live_worker("w2")];
        for verb in [Guarded::Drop, Guarded::Merge, Guarded::Park] {
            let idle = Live {
                workers: std::slice::from_ref(&exited),
                records: 0,
            };
            assert!(guard_check(&auth, verb, idle).is_ok());
            let busy = Live {
                workers: &workers,
                records: 0,
            };
            assert_eq!(
                guard_check(&auth, verb, busy).unwrap_err(),
                "thread auth has running workers (w1, w2); close them from thread auth's chat first."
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
