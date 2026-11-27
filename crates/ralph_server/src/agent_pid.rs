use crate::cursor_owner::write_file_atomic;
use crate::warn::warn_if_err;
use crate::workers::clear_marker;
use ralph_core::worker::{agent_pid_path, AgentPid};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub(crate) struct AgentPidRecord(PathBuf);

impl AgentPidRecord {
    pub(crate) fn new(store: &Path, id: &str) -> Self {
        Self(agent_pid_path(store, id))
    }

    pub(crate) fn read(&self) -> Option<AgentPid> {
        fs::read_to_string(&self.0)
            .ok()
            .and_then(|text| AgentPid::parse(&text))
    }

    pub(crate) fn write(&self, pid: u32) {
        if let Some(pid) = AgentPid::new(pid) {
            warn_if_err(
                write_file_atomic(&self.0, &pid.get().to_string()),
                format!("recording the agent pid in {}", self.0.display()),
            );
        }
    }

    pub(crate) fn remove(&self) {
        warn_if_err(
            clear_marker(&self.0),
            format!(
                "removing {}; the worker can read as exited while it stays",
                self.0.display()
            ),
        );
    }
}
