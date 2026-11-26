use super::requests::entry_ids;
use super::{OpencodeHost, Session};
use crate::cursor_owner::write_file;
use crate::warn::warn_if_err;
use crate::workers::clear_marker;
use ralph_core::worker::{
    gone_path, orphan_mark, orphan_owners, ExitMark, HandoffFiles, MarkWrite, Scope,
    OPENCODE_OWNER_DIR,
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

pub(crate) fn drop_orphan_owner(store: &Path, id: &str) -> io::Result<()> {
    let files = HandoffFiles::opencode(store, id);
    if files.session.exists() {
        return Ok(());
    }
    clear_marker(&files.owner)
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
        for path in [&orphan.owner, &resumable.owner, &resumable.session] {
            write_file(path, "").unwrap();
        }
        drop_orphan_owner(store.path(), "A").unwrap();
        drop_orphan_owner(store.path(), "B").unwrap();
        assert!(!orphan.owner.exists());
        assert!(resumable.owner.exists());
    }
}
