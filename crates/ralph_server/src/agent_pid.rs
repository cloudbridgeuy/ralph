use crate::cursor_owner::write_file_atomic;
use crate::subprocess::native_start;
use crate::warn::{warn, warn_if_err};
use crate::workers::clear_marker;
use ralph_core::worker::{agent_pid_path, AgentPid, AgentPidRecord};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub(crate) struct AgentPidFile(PathBuf);

impl AgentPidFile {
    pub(crate) fn new(store: &Path, id: &str) -> Self {
        Self(agent_pid_path(store, id))
    }

    pub(crate) fn read(&self) -> AgentPidRecord {
        fs::read_to_string(&self.0)
            .map_or(AgentPidRecord::Cleared, |text| AgentPidRecord::parse(&text))
    }

    pub(crate) fn write(&self, pid: u32) {
        if let Some(pid) = AgentPid::new(pid) {
            let record = AgentPidRecord::Recorded {
                pid,
                started: native_start(pid.get()),
            };
            warn_if_err(
                write_file_atomic(&self.0, &record.render()),
                format!("recording the agent pid in {}", self.0.display()),
            );
        }
    }

    pub(crate) fn remove(&self) {
        let Err(removal) = clear_marker(&self.0) else {
            return;
        };
        let path = self.0.display();
        match overwrite_in_place(&self.0, &AgentPidRecord::Cleared.render()) {
            Ok(()) => warn(format!(
                "removing {path}: {removal}; the file stays, emptied, and records no pid"
            )),
            Err(error) => warn(format!(
                "removing {path}: {removal}; emptying it failed: {error}; the pid stays recorded and the worker can read as exited"
            )),
        }
    }
}

fn overwrite_in_place(path: &Path, text: &str) -> io::Result<()> {
    OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)?
        .write_all(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_record_that_cannot_be_removed_reads_cleared() {
        let store = tempfile::tempdir().unwrap();
        let record = AgentPidFile::new(store.path(), "A");
        record.write(41);
        let dir = record.0.parent().unwrap();
        fs::set_permissions(dir, Permissions::from_mode(0o500)).unwrap();
        record.remove();
        let read = record.read();
        let stayed = record.0.exists();
        fs::set_permissions(dir, Permissions::from_mode(0o700)).unwrap();
        assert!(stayed);
        assert_eq!(read, AgentPidRecord::Cleared);
    }
}
