use super::requests::entry_ids;
use super::{OpencodeHost, Session};
use crate::cursor_owner::write_file;
use crate::warn::warn_if_err;
use crate::workers::clear_marker;
use ralph_core::worker::{
    gone_path, orphan_mark, orphan_owners, owner_step, ExitMark, HandoffFiles, MarkWrite,
    OwnerStep, RecordRead, Scope, WorkerId, OPENCODE_OWNER_DIR,
};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;

pub(super) fn mark_orphans(store: &Path, sessions: &HashMap<String, Session>) {
    let owners = entry_ids(store, OPENCODE_OWNER_DIR);
    let loaded: Vec<&str> = sessions
        .values()
        .map(|session| session.target.worker.as_str())
        .collect();
    for id in orphan_owners(&owners, &loaded) {
        let path = gone_path(store, id);
        let existing = fs::read_to_string(&path)
            .ok()
            .map(|text| ExitMark::parse(&text));
        if let MarkWrite::Write(mark) = orphan_mark(existing.as_ref()) {
            warn_if_err(
                write_file(&path, &mark.render()),
                format!("marking worker {id} gone"),
            );
        }
    }
}

pub(crate) fn owner_record_step(store: &Path, worker: &WorkerId) -> io::Result<OwnerStep> {
    let read = fs::read_to_string(HandoffFiles::opencode(store, worker.as_str()).session);
    let record = match &read {
        Ok(text) => RecordRead::Text(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => RecordRead::Missing,
        Err(_) => RecordRead::Failed,
    };
    owner_step(worker, record).map_err(io::Error::other)
}

pub(crate) fn drop_orphan_owner(store: &Path, worker: &WorkerId) -> io::Result<()> {
    match owner_record_step(store, worker)? {
        OwnerStep::Keep => Ok(()),
        OwnerStep::Drop => clear_marker(&HandoffFiles::opencode(store, worker.as_str()).owner),
    }
}

impl OpencodeHost {
    pub(super) fn mark_gone(&self, label: &str, how: &str) {
        if self.closed() {
            return;
        }
        let scope = Scope::Server(label.to_string());
        let reason = format!("{how}; see opencode-server.log");
        for session in self.sessions().values() {
            session.heartbeat.gone(&scope, &reason);
        }
    }

    pub(super) fn mark_exited(&self) {
        if self.closed() {
            return;
        }
        let reason = "the opencode server did not restart; see opencode-server.log";
        for session in self.sessions().values() {
            session.heartbeat.gone(&Scope::Worker, reason);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_owner_without_a_session_record_is_dropped() {
        let store = tempfile::tempdir().unwrap();
        let orphan = HandoffFiles::opencode(store.path(), "A");
        let resumable = HandoffFiles::opencode(store.path(), "B");
        for path in [&orphan.owner, &resumable.owner] {
            write_file(path, "").unwrap();
        }
        let record = r#"{"session_id":"s","cwd":"/w","model":"m","inbox":"/i"}"#;
        write_file(&resumable.session, record).unwrap();
        for id in ["A", "B"] {
            drop_orphan_owner(store.path(), &WorkerId::parse(id).unwrap()).unwrap();
        }
        assert!(!orphan.owner.exists());
        assert!(resumable.owner.exists());
    }
}
