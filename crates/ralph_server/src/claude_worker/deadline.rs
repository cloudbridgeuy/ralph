use super::{ClaudeHost, ClaudeWorker};
use crate::codex_worker::resume::Resumed;
use crate::workers::resume_error::ResumeError;
use ralph_core::worker::{HarnessId, WorkerId};

impl ClaudeHost {
    pub(super) fn resume_one(&self, key: &WorkerId) -> Result<ClaudeWorker, ResumeError> {
        let id = key.as_str();
        let files = self.files(id);
        let resumed = Resumed {
            agent: HarnessId::Claude.as_str(),
            id,
            store: &self.store_dir,
            files: &files,
        };
        resumed
            .launch(|record, request| self.launch(id, &request, Some(&record)))
            .and_then(|worker| resumed.adopt(worker, &self.closed))
            .inspect_err(|error| resumed.report(error))
    }
}
