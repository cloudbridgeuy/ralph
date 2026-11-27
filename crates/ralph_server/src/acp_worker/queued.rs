use super::*;
use crate::workers::headless::{deliver_to_worker, drain_queued};
use ralph_core::worker::{QueuedFacts, QueuedOwner, QueuedWorker};

fn queued_worker(exited: Option<bool>) -> QueuedWorker {
    match exited {
        None => QueuedWorker::Absent,
        Some(true) => QueuedWorker::Exited,
        Some(false) => QueuedWorker::Alive,
    }
}

impl CursorHost {
    fn queued_facts(&self, id: &str) -> QueuedFacts {
        QueuedFacts {
            worker: queued_worker(self.workers().get(id).map(CursorWorker::exited)),
            starting: locked(&self.starting).contains_key(id),
            owner: QueuedOwner::Missing,
        }
    }

    pub(super) fn deliver_queued(
        &self,
        id: &str,
        dir: fn(&HandoffFiles) -> &PathBuf,
        deliver: fn(&mut CursorWorker, String, &str) -> Result<(), String>,
        lost: fn(&HandoffFiles, &Path),
    ) {
        let files = self.files(id);
        drain_queued(
            dir(&files),
            || self.queued_facts(id),
            |text, name| {
                deliver_to_worker(self.workers().get_mut(id), CURSOR_AGENT.name, |worker| {
                    deliver(worker, text, name)
                })
            },
            |entry| lost(&files, entry),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cursor_owner::claim_owner;
    use ralph_core::worker::lost_marker_name;

    fn host(store: &Path) -> CursorHost {
        CursorHost {
            agy: false,
            store_dir: store.to_path_buf(),
            workers: Mutex::new(HashMap::new()),
            starting: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
        }
    }

    fn queued(dir: &Path, name: &str) -> PathBuf {
        write_file(&dir.join(name), "hello").unwrap();
        dir.join(name)
    }

    #[test]
    fn agy_host_leaves_foreign_requests_and_cursor_files_alone(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let store = tempfile::tempdir()?;
        let agy = HandoffFiles::agy(store.path(), "A");
        let cursor = HandoffFiles::cursor(store.path(), "A");
        write_file(
            &agy.owner,
            &ralph_core::worker::OwnerRecord {
                chat_pid: std::process::id().wrapping_add(1),
                chat_start: "other".into(),
                group: 1,
                group_start: "other".into(),
                instance: None,
                agent_start: None,
            }
            .render(),
        )?;
        write_file(&agy.spawn, "request")?;
        write_file(&agy.close, "")?;
        write_file(&agy.answer, "answer")?;
        write_file(&agy.prompt.join("1"), "task")?;
        write_file(&cursor.owner, "cursor")?;
        let mut agy_host = host(store.path());
        agy_host.agy = true;
        agy_host.poll();
        assert!(
            agy.owner.exists() && agy.close.exists() && agy.answer.exists() && agy.spawn.exists()
        );
        assert!(agy.prompt.join("1").exists());
        assert_eq!(fs::read_to_string(cursor.owner)?, "cursor");
        Ok(())
    }

    #[test]
    fn an_exited_worker_is_queued_as_exited() {
        assert_eq!(queued_worker(Some(true)), QueuedWorker::Exited);
        assert_eq!(queued_worker(Some(false)), QueuedWorker::Alive);
        assert_eq!(queued_worker(None), QueuedWorker::Absent);
    }

    #[test]
    fn a_prompt_with_no_worker_leaves_a_lost_marker() {
        let store = tempfile::tempdir().unwrap();
        let files = HandoffFiles::cursor(store.path(), "A");
        let entry = queued(&files.prompt, "0001");
        host(store.path()).poll();
        assert!(!entry.exists());
        assert!(files.prompt.join(lost_marker_name("0001")).exists());
    }

    #[test]
    fn a_prompt_with_a_stale_owner_and_no_worker_leaves_a_lost_marker() {
        let store = tempfile::tempdir().unwrap();
        let files = HandoffFiles::cursor(store.path(), "A");
        claim_owner(&files.owner).unwrap();
        let entry = queued(&files.prompt, "0001");
        host(store.path()).poll();
        assert!(!entry.exists());
        assert!(files.prompt.join(lost_marker_name("0001")).exists());
    }

    #[test]
    fn a_prompt_while_starting_stays_queued() {
        let store = tempfile::tempdir().unwrap();
        let files = HandoffFiles::cursor(store.path(), "A");
        let host = host(store.path());
        locked(&host.starting).insert("A".to_string(), 0);
        let entry = queued(&files.prompt, "0001");
        host.poll();
        assert!(entry.exists());
        assert!(!files.prompt.join(lost_marker_name("0001")).exists());
    }

    #[test]
    fn an_interrupt_with_no_worker_reports_gone() {
        let store = tempfile::tempdir().unwrap();
        let files = HandoffFiles::cursor(store.path(), "A");
        let entry = queued(&files.interrupt, "0001");
        host(store.path()).poll();
        assert!(!entry.exists());
        assert_eq!(
            fs::read_to_string(files.interrupt_result.join("0001"))
                .ok()
                .as_deref(),
            Some("gone")
        );
    }
}
