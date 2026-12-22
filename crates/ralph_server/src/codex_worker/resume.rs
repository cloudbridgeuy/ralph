use super::*;
use crate::workers::resume_error::ResumeError;

pub(crate) struct Resumed<'a> {
    pub(crate) agent: &'a str,
    pub(crate) id: &'a str,
    pub(crate) store: &'a Path,
    pub(crate) files: &'a HandoffFiles,
}

impl Resumed<'_> {
    pub(crate) fn report(&self, error: &ResumeError) {
        let message = error.report(self.agent, self.id);
        warn(&message);
        if error.writes_error_file(false) {
            write_file(&self.files.error, &message).ok();
        }
    }

    pub(crate) fn launch<W>(
        &self,
        launch: impl FnOnce(SessionRecord, SpawnRequest) -> Result<W, String>,
    ) -> Result<W, ResumeError> {
        let files = self.files;
        let record = fs::read_to_string(&files.session)
            .ok()
            .and_then(|text| SessionRecord::parse(&text))
            .ok_or(ResumeError::UnreadableRecord)?;
        let facts = ResumeFacts {
            owned: files.owner.exists(),
            worktree_exists: record.cwd.is_dir(),
        };
        if let Resume::Skip(message) =
            resume_decision_for(self.agent, self.id, &record, self.store, facts)
        {
            let owned = facts.owned;
            return Err(ResumeError::Skipped { message, owned });
        }
        let git = crate::workers::Workers::resume_git(self.store, self.id, self.agent, &record)
            .map_err(ResumeError::Launch)?;
        claim_owner(&files.owner).map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => ResumeError::OwnedElsewhere,
            _ => ResumeError::Claim(e),
        })?;
        let exe = std::env::current_exe().map_err(|_| {
            fs::remove_file(&files.owner).ok();
            ResumeError::NoExecutable
        })?;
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
        launch(record, request).map_err(|message| {
            fs::remove_file(&files.owner).ok();
            ResumeError::Launch(message)
        })
    }

    pub(crate) fn adopt<W>(
        &self,
        worker: W,
        closed: &AtomicBool,
        notice: &dyn Fn(&str),
    ) -> Result<W, ResumeError> {
        let ready = ready_path(self.store, self.id);
        if !closed.load(Ordering::SeqCst) && write_file(&ready, "").is_ok() {
            fs::remove_file(&self.files.error).ok();
            notice(&format!("{} session {} resumed", self.agent, self.id));
            return Ok(worker);
        }
        fs::remove_file(ready).ok();
        Err(ResumeError::NotAdopted)
    }
}

impl CodexHost {
    #[cfg(test)]
    pub fn new(store_dir: PathBuf) -> Arc<Self> {
        Self::with_notice(store_dir, Arc::new(|message| crate::warn::notice(message)))
    }

    pub(crate) fn with_notice(
        store_dir: PathBuf,
        notice: crate::workers::headless::ResumeNotice,
    ) -> Arc<Self> {
        for id in request_ids(&store_dir, CODEX_OWNER_DIR) {
            sweep_owner(&HandoffFiles::codex(&store_dir, &id));
        }
        Arc::new(Self {
            store_dir,
            workers: Mutex::new(HashMap::new()),
            starting: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
            notice,
        })
    }

    pub(super) fn resume_all(&self) {
        for key in worker_ids(&self.store_dir, CODEX_SESSION_DIR) {
            if let Ok(worker) = self.resume_one(&key) {
                locked(&self.workers).insert(key, worker);
            }
        }
    }

    pub(super) fn resume_one(&self, key: &WorkerId) -> Result<CodexWorker, ResumeError> {
        let id = key.as_str();
        let files = self.files(id);
        let resumed = Resumed {
            agent: HarnessId::Codex.as_str(),
            id,
            store: &self.store_dir,
            files: &files,
        };
        resumed
            .launch(|record, request| self.launch(id, &request, Launch::Resume(record)))
            .and_then(|worker| resumed.adopt(worker, &self.closed, &*self.notice))
            .inspect_err(|error| resumed.report(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn a_resumed_session_keeps_the_scheduled_flag() {
        for scheduled in [false, true] {
            let dir = TempDir::new().unwrap();
            let store = dir.path();
            let files = HandoffFiles::codex(store, "w");
            let record = SessionRecord {
                session_id: "s".into(),
                cwd: store.to_path_buf(),
                inbox: store.join("inbox"),
                store: Some(store.to_path_buf()),
                model: None,
                effort: None,
                permissions: None,
                scheduled,
            };
            if scheduled {
                write_file(
                    &ralph_core::worker::spawn_record_path(store, "w"),
                    r#"{"placement":"cwd"}"#,
                )
                .unwrap();
            }
            write_file(&files.session, &record.render()).unwrap();
            let resumed = Resumed {
                agent: "codex",
                id: "w",
                store,
                files: &files,
            };
            let flag = resumed.launch(|_, request| Ok(request.scheduled));
            assert_eq!(flag.ok(), Some(scheduled));
        }
    }
}
