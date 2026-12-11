use super::requests::worker_ids;
use super::{record_usage, OpencodeHost, Server, Session};
use crate::agent_pid::AgentPidFile;
use crate::cursor_owner::write_file;
use crate::warn::{warn, warn_if_err};
use crate::worker_events::push_event;
use crate::workers::clear_marker;
use ralph_core::worker::{
    gone_path, orphan_mark, orphan_owners, owner_step, server_link, ExitMark, HandoffFiles,
    MarkWrite, OwnerStep, RecordRead, Scope, ServerLink, SessionId, WorkerEvent, WorkerId,
    OPENCODE_OWNER_DIR,
};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::PoisonError;

pub(super) fn mark_orphans(store: &Path, sessions: &HashMap<SessionId, Session>) {
    let owners = worker_ids(store, OPENCODE_OWNER_DIR);
    let loaded: Vec<&WorkerId> = sessions
        .values()
        .map(|session| &session.target.worker)
        .collect();
    for id in orphan_owners(&owners, &loaded) {
        AgentPidFile::new(store, id.as_str()).remove();
        let path = gone_path(store, id.as_str());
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

fn record_pids(store: &Path, sessions: &HashMap<SessionId, Session>, pid: u32) {
    for session in sessions.values().filter(|session| session.verified) {
        AgentPidFile::new(store, session.target.worker.as_str()).write(pid);
    }
}

pub(super) enum ServerEnd<'a> {
    Lost { label: &'a str, how: &'a str },
    ChatExit,
}

impl OpencodeHost {
    pub(super) fn end_server(&self, end: ServerEnd<'_>, stop: impl FnOnce()) {
        match end {
            ServerEnd::Lost { label, how } => self.mark_gone(label, how),
            ServerEnd::ChatExit => self.remove_server_pids(),
        }
        stop();
    }

    pub(super) fn stop_when_idle(&self) {
        let idle = self.sessions().is_empty();
        let taken = if idle { self.server().take() } else { None };
        taken.into_iter().for_each(Server::stop);
    }

    pub(super) fn mark_gone(&self, label: &str, how: &str) {
        if self.closed() {
            return;
        }
        let scope = Scope::Server(label.to_string());
        let reason = format!("{how}; see opencode-server.log");
        for session in self.sessions().values() {
            session.heartbeat.gone(&scope, &reason);
        }
        self.remove_server_pids();
    }

    pub(super) fn record_server_pid(&self) {
        let sessions = self.sessions();
        if let Some(server) = self.server().as_ref() {
            record_pids(&self.store_dir, &sessions, server.child.id());
        }
    }

    pub(super) fn remove_server_pids(&self) {
        for session in self.sessions().values() {
            AgentPidFile::new(&self.store_dir, session.target.worker.as_str()).remove();
        }
    }

    pub(super) fn link(&self) -> ServerLink {
        let supervisor = *self.link.lock().unwrap_or_else(PoisonError::into_inner);
        server_link(self.server_alive(), supervisor)
    }

    pub(super) fn give_up(&self) {
        *self.link.lock().unwrap_or_else(PoisonError::into_inner) = ServerLink::GaveUp;
        self.mark_exited();
    }

    pub(super) fn drop_session(&self, session_id: &SessionId) {
        let removed = self.sessions().remove(session_id);
        if let Some(mut session) = removed {
            record_usage(session_id, &session.target, None, &session.usage.take());
        }
    }

    pub(super) fn forget_locally(&self, id: &WorkerId, session_id: &SessionId) {
        let events = self.worker(id, session_id).events;
        push_event(&events, WorkerEvent::Closed);
        self.apply_events(id, session_id);
        self.drop_session(session_id);
        warn(format!(
            "worker {id}: server session not deleted ({session_id}); the opencode server did not restart"
        ));
    }

    fn mark_exited(&self) {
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
    use crate::workers::exit_scope;
    use ralph_core::worker::AgentPidRecord;
    use std::sync::Arc;

    const DEAD_PID: u32 = 2_147_483_646;

    fn host_with_session(store: &Path) -> Arc<OpencodeHost> {
        let record = r#"{"session_id":"s","cwd":"/w","model":"m","inbox":"/i"}"#;
        write_file(&HandoffFiles::opencode(store, "A").session, record).unwrap();
        OpencodeHost::new(store.to_path_buf())
    }

    #[test]
    fn only_a_verified_session_records_the_server_pid() {
        let store = tempfile::tempdir().unwrap();
        let host = host_with_session(store.path());
        let pid = AgentPidFile::new(store.path(), "A");
        record_pids(store.path(), &host.sessions(), 41);
        assert_eq!(pid.read(), AgentPidRecord::Cleared);
        for session in host.sessions().values_mut() {
            session.verified = true;
        }
        record_pids(store.path(), &host.sessions(), 41);
        assert!(matches!(
            pid.read(),
            AgentPidRecord::Recorded { pid, .. } if pid.get() == 41
        ));
    }

    #[test]
    fn a_server_is_stopped_only_after_its_records_are_settled() {
        let store = tempfile::tempdir().unwrap();
        let host = host_with_session(store.path());
        let pid = AgentPidFile::new(store.path(), "A");
        let at_stop = |end| {
            pid.write(DEAD_PID);
            let mut seen = None;
            host.end_server(end, || {
                seen = Some((pid.read(), exit_scope(store.path(), "A")));
            });
            seen
        };
        assert_eq!(
            at_stop(ServerEnd::ChatExit),
            Some((AgentPidRecord::Cleared, None))
        );
        let lost = ServerEnd::Lost {
            label: "pid 7",
            how: "process exited",
        };
        assert_eq!(
            at_stop(lost),
            Some((
                AgentPidRecord::Cleared,
                Some(Scope::Server("pid 7".to_string()))
            ))
        );
        pid.write(DEAD_PID);
        host.shutdown();
        assert_eq!(pid.read(), AgentPidRecord::Cleared);
    }

    #[test]
    fn a_new_host_drops_the_pids_of_the_old_chat() {
        let store = tempfile::tempdir().unwrap();
        write_file(&HandoffFiles::opencode(store.path(), "C").owner, "").unwrap();
        let pids = ["A", "C"].map(|id| AgentPidFile::new(store.path(), id));
        for pid in &pids {
            pid.write(DEAD_PID);
        }
        host_with_session(store.path());
        for pid in &pids {
            assert_eq!(pid.read(), AgentPidRecord::Cleared);
        }
    }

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
