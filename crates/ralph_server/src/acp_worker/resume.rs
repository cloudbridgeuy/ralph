use super::*;
use crate::workers::resume_error::ResumeError;

impl CursorHost {
    pub(super) fn resume_all(&self) {
        for key in worker_ids(&self.store_dir, self.dir(CURSOR_SESSION_DIR, "agy-session")) {
            if let Ok(worker) = self.resume_one(&key) {
                self.workers().insert(key, worker);
            }
        }
    }

    pub(super) fn resume_one(&self, key: &WorkerId) -> Result<CursorWorker, ResumeError> {
        let id = key.as_str();
        let files = self.files(id);
        self.relaunch(id, &files)
            .and_then(|worker| self.adopt_resumed(id, worker))
            .inspect_err(|error| {
                let message = match error {
                    ResumeError::Launch(message) => message.clone(),
                    other => other.report(self.agent().name, id),
                };
                warn(message.clone());
                if error.writes_error_file(true) {
                    write_file(&files.error, &message).ok();
                }
            })
    }

    fn agent(&self) -> &'static AcpAgent {
        if self.agy {
            &AGY_AGENT
        } else {
            &CURSOR_AGENT
        }
    }

    fn relaunch(&self, id: &str, files: &HandoffFiles) -> Result<CursorWorker, ResumeError> {
        if files.owner.exists() && !self.agy {
            return Err(ResumeError::OwnedElsewhere);
        }
        let record = fs::read_to_string(&files.session)
            .ok()
            .and_then(|text| SessionRecord::parse(&text))
            .ok_or(ResumeError::UnreadableRecord)?;
        if let Resume::Skip(message) =
            recovery::resume(self.agent(), id, &record, &self.store_dir, true)
        {
            let owned = files.owner.exists();
            return Err(ResumeError::Skipped { message, owned });
        }
        let git =
            crate::workers::Workers::resume_git(&self.store_dir, id, self.agent().name, &record)
                .map_err(ResumeError::Launch)?;
        if self.agy {
            let _lock = recovery::lock(&files.owner).map_err(|_| ResumeError::Locked)?;
            if files.owner.exists() && !crate::cursor_owner::reclaim_agy(&files.owner) {
                return Err(ResumeError::OwnerNotReclaimed);
            }
            journal::recover(&self.store_dir, id).map_err(ResumeError::Journal)?;
        }
        let exe = std::env::current_exe().map_err(|_| ResumeError::NoExecutable)?;
        if !record.cwd.is_dir() {
            return Err(ResumeError::WorktreeGone(record.cwd));
        }
        let request = SpawnRequest {
            worktree: record.cwd.clone(),
            exe,
            inbox: record.inbox.clone(),
            task: String::new(),
            at: now_secs(),
            snapshots: git
                && snapshots_enabled(AppConfig::load().ok().map(|config| config.changes.enabled)),
            model: record.model.clone(),
            scheduled: record.scheduled,
        };
        if self.agy && !recovery::claim_saved(files, &record) {
            return Err(ResumeError::SavedClaimRefused);
        }
        let started = match (self.agy, record.permissions) {
            (false, Some(mode)) => PrintWorker::start(id, &request, files, Some(&record), mode)
                .map(CursorWorker::Print),
            _ => {
                let launch = Launch::Resume {
                    record,
                    store: self.store_dir.clone(),
                };
                self.launch(id, &request, launch)
                    .map(|worker| CursorWorker::Acp(Box::new(worker)))
            }
        };
        started.map_err(|message| {
            if self.agy {
                recovery::remove_owned(&files.owner);
            }
            ResumeError::Launch(message)
        })
    }

    fn adopt_resumed(&self, id: &str, worker: CursorWorker) -> Result<CursorWorker, ResumeError> {
        let ready = ready_path(&self.store_dir, id);
        if !self.closed.load(Ordering::SeqCst) && write_file(&ready, "").is_ok() {
            return Ok(worker);
        }
        drop(worker);
        if self.agy {
            self.forget(id, false);
        } else {
            fs::remove_file(ready).ok();
        }
        Err(ResumeError::NotAdopted)
    }
}
