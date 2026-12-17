use super::session::fresh_session_id;
use super::{post_problem, post_prompt, OpencodeHost, Session, Target};
use crate::agent_pid::AgentPidFile;
use crate::config::configured_permission_mode;
use crate::cursor_owner::{
    now_secs, take_answer, write_file, write_file_atomic, write_interrupt_result,
};
use crate::warn::warn;
use crate::worker_events::Events;
use crate::workers::exit_scope;
use crate::workers::headless::{
    deliver_to_worker, drain_queued, mark_prompt_lost, report_interrupt_gone, Heartbeat,
};
use ralph_core::snapshot::WorkerSite;
use ralph_core::worker::{
    check_created_session, close_starts_server, create_session_body, keeps_interrupt_request,
    opencode_queued_facts, request_stale, session_removal, task_prompt, ActivityState,
    HandoffFiles, HeadlessState, HeadlessWorker, OpencodeRecord, OpencodeSessionFacts,
    OpencodeSpawn, OpencodeTurnUsage, PermissionAnswer, PermissionMode, QueuedFacts, SessionId,
    SessionRemoval, SessionSpec, TurnState, WorkerCommand, WorkerEvent, WorkerId, WorkerMarkers,
    OPENCODE_ANSWER_DIR, OPENCODE_CLOSE_DIR, OPENCODE_INTERRUPT_DIR, OPENCODE_PREFLIGHT_DIR,
    OPENCODE_PROMPT_DIR, OPENCODE_SPAWN_DIR,
};
use std::fs;
use std::path::Path;
use std::sync::Arc;

pub(crate) fn entry_ids(store_dir: &Path, dir: &str) -> Vec<String> {
    let mut ids: Vec<String> = fs::read_dir(store_dir.join(dir))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| !name.starts_with('.'))
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

pub(super) fn worker_ids(store_dir: &Path, dir: &str) -> Vec<WorkerId> {
    entry_ids(store_dir, dir)
        .iter()
        .filter_map(|name| WorkerId::parse(name).ok())
        .collect()
}

fn session_gone_at_send(reported_outcome: Option<bool>) -> Result<(), String> {
    match reported_outcome {
        Some(_) => Ok(()),
        None => Err("worker has no running opencode session".to_string()),
    }
}

impl OpencodeHost {
    pub(super) fn poll(&self) {
        for session in self.sessions().values() {
            session.heartbeat.retry_gone();
        }
        for id in worker_ids(&self.store_dir, OPENCODE_CLOSE_DIR) {
            self.close(&id);
        }
        for id in worker_ids(&self.store_dir, OPENCODE_ANSWER_DIR) {
            self.answer(&id);
        }
        for id in worker_ids(&self.store_dir, OPENCODE_PROMPT_DIR) {
            self.deliver(&id, false);
        }
        for id in worker_ids(&self.store_dir, OPENCODE_INTERRUPT_DIR) {
            self.deliver(&id, true);
        }
        for id in worker_ids(&self.store_dir, OPENCODE_PREFLIGHT_DIR) {
            self.preflight(&id);
        }
        for id in worker_ids(&self.store_dir, OPENCODE_SPAWN_DIR) {
            self.spawn(&id);
        }
    }

    pub(super) fn send(&self, session_id: &SessionId, target: &Target, text: &str) {
        let result = self
            .worker(&target.worker, session_id)
            .send(WorkerCommand::Prompt(text.to_string()));
        if let Err(message) = result {
            if let Some(session) = self.sessions().get_mut(session_id) {
                session.turn.in_flight = false;
            }
            post_problem(target, &format!("could not send the prompt: {message}"));
        }
    }

    fn find(&self, id: &WorkerId) -> Option<(SessionId, Target)> {
        self.sessions()
            .iter()
            .find(|(_, session)| session.target.worker == *id)
            .map(|(session_id, session)| (session_id.clone(), session.target.clone()))
    }

    fn fail(&self, id: &WorkerId, message: &str) {
        write_file(&self.files(id).error, message).ok();
    }

    fn preflight(&self, id: &WorkerId) {
        let preflight = HandoffFiles::opencode_preflight(&self.store_dir, id.as_str());
        let fresh = fs::read_to_string(&preflight)
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .is_some_and(|at| !request_stale(at, now_secs()));
        fs::remove_file(&preflight).ok();
        if !fresh {
            return;
        }
        let healthy_path = HandoffFiles::opencode_healthy(&self.store_dir, id.as_str());
        let healthy = self.start_server().and_then(|_| {
            write_file(&healthy_path, "")
                .map_err(|e| format!("could not write the opencode healthy marker: {e}"))
        });
        if let Err(message) = healthy {
            self.fail(id, &message);
        }
    }

    fn spawn(&self, id: &WorkerId) {
        let files = self.files(id);
        let request = fs::read_to_string(&files.spawn)
            .ok()
            .and_then(|text| OpencodeSpawn::parse(&text))
            .filter(|request| !request_stale(request.at, now_secs()));
        let Some(request) = request else {
            fs::remove_file(&files.spawn).ok();
            return;
        };
        fs::remove_file(&files.spawn).ok();
        if self.find(id).is_some() {
            self.fail(id, "worker is already running");
            return;
        }
        let permissions =
            configured_permission_mode("opencode", |config| config.opencode.permissions_setting());
        if let Err(message) = self.create(id, &request, permissions) {
            self.fail(id, &message);
        }
    }

    fn create(
        &self,
        id: &WorkerId,
        request: &OpencodeSpawn,
        permissions: PermissionMode,
    ) -> Result<(), String> {
        let api = self.start_server()?;
        let session_id = fresh_session_id(id)?;
        let spec = SessionSpec {
            id: &session_id,
            directory: &request.worktree,
            model: &request.model,
            permissions,
        };
        let reply = api.post_retrying("/api/session", &create_session_body(&spec).to_string())?;
        check_created_session(&spec, &reply)
            .map_err(|mismatch| format!("opencode did not create a fresh session: {mismatch}"))?;
        let files = self.files(id);
        let record = OpencodeRecord {
            session_id: session_id.clone(),
            cwd: request.worktree.clone(),
            model: request.model.to_string(),
            inbox: request.inbox.clone(),
            scheduled: false,
        };
        write_file_atomic(&files.session, &record.render())
            .map_err(|e| format!("could not write the opencode session record: {e}"))?;
        let markers = WorkerMarkers::new(&self.store_dir, id.as_str());
        let heartbeat = Heartbeat::new(markers.activity.clone(), markers.gone.clone());
        heartbeat.clear();
        heartbeat.set_state(ActivityState::Running);
        let text = task_prompt(&request.task, false);
        let mut turn = TurnState::default();
        turn.prompted(&text);
        self.sessions().insert(
            session_id.clone(),
            Session {
                target: Target {
                    worker: id.clone(),
                    markers: markers.clone(),
                    inbox: request.inbox.clone(),
                    site: request.snapshots.then(|| WorkerSite {
                        store: self.store_dir.clone(),
                        id: id.to_string(),
                        worktree: request.worktree.clone(),
                    }),
                },
                turn,
                verified: true,
                heartbeat,
                state: HeadlessState::default(),
                events: Events::default(),
                usage: OpencodeTurnUsage::new(&request.model.to_string()),
            },
        );
        if let Err(message) = post_prompt(&api, &session_id, &text) {
            self.sessions().remove(&session_id);
            AgentPidFile::new(&self.store_dir, id.as_str()).remove();
            fs::remove_file(&files.session).ok();
            api.delete(&format!("/api/session/{session_id}")).ok();
            return Err(format!("could not send the first prompt: {message}"));
        }
        self.record_server_pid();
        crate::cursor_owner::claim_owner(&files.owner)
            .and_then(|()| write_file(&markers.ready, ""))
            .map_err(|e| format!("could not write the worker markers: {e}"))
    }

    fn queued_facts(&self, id: &WorkerId) -> QueuedFacts {
        let verified = self
            .sessions()
            .values()
            .find(|session| session.target.worker == *id)
            .map(|session| session.verified);
        opencode_queued_facts(verified.map(|verified| OpencodeSessionFacts {
            verified,
            server_up: self.api().is_some(),
            exit: exit_scope(&self.store_dir, id.as_str()),
        }))
    }

    fn deliver(&self, id: &WorkerId, interrupt: bool) {
        let files = self.files(id);
        let dir = if interrupt {
            &files.interrupt
        } else {
            &files.prompt
        };
        drain_queued(
            dir,
            || self.queued_facts(id),
            |text, name| {
                deliver_to_worker(self.find(id), "opencode", |(session_id, target)| {
                    let mut outcome = None;
                    if interrupt {
                        let was_in_flight = self
                            .sessions()
                            .get(&session_id)
                            .is_some_and(|session| session.turn.in_flight);
                        self.request_interrupt(&session_id, true);
                        outcome = self.interrupt(id, &session_id, &text);
                        if !keeps_interrupt_request(outcome, was_in_flight) {
                            self.request_interrupt(&session_id, false);
                        }
                        if let Some(cancelled) = outcome {
                            write_interrupt_result(&files.interrupt_result, name, cancelled.into());
                        }
                    }
                    let prompted = self.sessions().get_mut(&session_id).map(|session| {
                        session.turn.prompted(&text);
                        session.heartbeat.set_state(ActivityState::Running);
                    });
                    if prompted.is_none() {
                        return session_gone_at_send(outcome);
                    }
                    self.send(&session_id, &target, &text);
                    Ok(())
                })
            },
            |entry| {
                if interrupt {
                    report_interrupt_gone(&files.interrupt_result, entry);
                } else {
                    mark_prompt_lost(entry);
                }
            },
        );
    }

    fn request_interrupt(&self, session_id: &SessionId, requested: bool) {
        if let Some(session) = self.sessions().get_mut(session_id) {
            session.turn.interrupt_requested = requested;
        }
    }

    fn interrupt(&self, id: &WorkerId, session_id: &SessionId, text: &str) -> Option<bool> {
        self.worker(id, session_id)
            .send(WorkerCommand::Interrupt(text.to_string()))
            .ok();
        self.apply_events(id, session_id)
            .into_iter()
            .find_map(|event| match event {
                WorkerEvent::Interrupted { outcome, .. } => outcome,
                _ => None,
            })
    }

    fn answer(&self, id: &WorkerId) {
        take_answer(&self.files(id), |text| self.reply_permission(id, text));
    }

    fn reply_permission(&self, id: &WorkerId, text: &str) -> Result<(), String> {
        let answer = PermissionAnswer::decode(text)?;
        let (session_id, heartbeat) = {
            let sessions = self.sessions();
            let (session_id, session) = sessions
                .iter()
                .find(|(_, session)| session.target.worker == *id)
                .ok_or("worker has no running opencode session")?;
            (session_id.clone(), Arc::clone(&session.heartbeat))
        };
        self.worker(id, &session_id)
            .send(WorkerCommand::AnswerPermission(answer))
            .map(|()| heartbeat.touch())
    }

    pub(super) fn close(&self, id: &WorkerId) {
        let files = self.files(id);
        let directory = fs::read_to_string(&files.session)
            .ok()
            .and_then(|text| OpencodeRecord::parse(&text))
            .map(|record| record.cwd);
        match self.delete_session(id) {
            Ok(removal) => {
                if removal == SessionRemoval::Delete
                    && crate::workers::Workers::may_clean_workspace(
                        &self.store_dir,
                        id.as_str(),
                        ralph_core::worker::HarnessId::Opencode,
                    )
                {
                    self.evict(directory.as_deref());
                }
                self.forget(id);
                self.stop_when_idle();
            }
            Err(message) => self.fail(id, &message),
        }
        fs::remove_file(&files.close).ok();
    }

    fn evict(&self, directory: Option<&Path>) {
        let (Some(api), Some(directory)) = (self.api(), directory) else {
            return;
        };
        if let Err(message) = api.evict_location(&directory.to_string_lossy()) {
            warn(format!("could not evict the opencode location: {message}"));
        }
    }

    fn delete_session(&self, id: &WorkerId) -> Result<SessionRemoval, String> {
        let removal = session_removal(self.link());
        let Some(session_id) = self
            .find(id)
            .map(|(session_id, _)| session_id)
            .or_else(|| self.recorded_session_id(id))
        else {
            return Ok(removal);
        };
        if close_starts_server(removal, self.api().is_some()) {
            self.start_server()?;
        }
        match removal {
            SessionRemoval::ForgetLocal => {
                self.forget_locally(id, &session_id);
            }
            SessionRemoval::Delete => self.delete_on_server(id, &session_id)?,
        }
        Ok(removal)
    }

    fn delete_on_server(&self, id: &WorkerId, session_id: &SessionId) -> Result<(), String> {
        let running = self
            .sessions()
            .get(session_id)
            .is_some_and(|session| session.turn.in_flight);
        if running {
            self.interrupt(id, session_id, "");
        }
        self.worker(id, session_id).send(WorkerCommand::Close)?;
        self.apply_events(id, session_id);
        self.drop_session(session_id);
        Ok(())
    }

    fn recorded_session_id(&self, id: &WorkerId) -> Option<SessionId> {
        fs::read_to_string(&self.files(id).session)
            .ok()
            .and_then(|text| OpencodeRecord::parse(&text))
            .map(|record| record.session_id)
    }

    fn forget(&self, id: &WorkerId) {
        let files = HandoffFiles::opencode(&self.store_dir, id.as_str());
        fs::remove_file(&files.session).ok();
        fs::remove_file(&files.answer).ok();
        fs::remove_dir_all(&files.prompt).ok();
        fs::remove_dir_all(&files.interrupt).ok();
        fs::remove_dir_all(&files.interrupt_result).ok();
        let markers = WorkerMarkers::new(&self.store_dir, id.as_str());
        fs::remove_file(&markers.ready).ok();
        AgentPidFile::new(&self.store_dir, id.as_str()).remove();
        fs::remove_file(&markers.gone).ok();
        fs::remove_file(&files.owner).ok();
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::Server;
    use super::*;
    use crate::transport::http::HttpSse;
    use ralph_core::worker::{AgentPidRecord, Scope};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::os::unix::process::CommandExt;
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::{Mutex, PoisonError};
    use std::thread;

    type Requests = Arc<Mutex<Vec<String>>>;

    fn answer_one(stream: TcpStream, requests: &Requests, reply: &str) -> std::io::Result<()> {
        let mut reader = BufReader::new(stream);
        let mut request = String::new();
        reader.read_line(&mut request)?;
        let mut length = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line)?;
            match line.trim().to_lowercase().split_once(": ") {
                Some(("content-length", value)) => length = value.parse().unwrap_or(0),
                Some(_) => {}
                None => break,
            }
        }
        reader.by_ref().take(length).read_to_end(&mut Vec::new())?;
        requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request.trim_end_matches(" HTTP/1.1\r\n").to_string());
        reader.into_inner().write_all(reply.as_bytes())
    }

    pub(in crate::opencode_worker) fn serve_stub(
        host: &OpencodeHost,
        status: &str,
        body: &str,
    ) -> Requests {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Requests::default();
        let seen = Arc::clone(&requests);
        let length = body.len();
        let reply = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
        );
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                answer_one(stream, &seen, &reply).ok();
            }
        });
        let child = Command::new("sleep")
            .arg("60")
            .process_group(0)
            .spawn()
            .unwrap();
        *host.server() = Some(Server {
            child,
            api: HttpSse::new(port, "secret"),
            tree: Vec::new(),
            record: host.store_dir.join("server-record"),
        });
        requests
    }

    #[test]
    fn create_fails_when_the_server_returns_an_old_session() {
        let store = tempfile::tempdir().unwrap();
        let host = OpencodeHost::new(store.path().to_path_buf());
        let old = r#"{"data":{"id":"ses_ralphA","model":{"id":"old","providerID":"p"},"permissions":[]}}"#;
        let requests = serve_stub(&host, "200 OK", old);
        let request = OpencodeSpawn {
            worktree: PathBuf::from("/w"),
            inbox: store.path().join("inbox"),
            model: "p/new".parse().unwrap(),
            task: "t".to_string(),
            at: now_secs(),
            snapshots: false,
        };
        let created = host.create(&worker("A"), &request, PermissionMode::Ask);
        host.shutdown();
        assert!(created.is_err(), "{created:?}");
        assert!(!host.files(&worker("A")).session.exists());
        let requests = requests.lock().unwrap_or_else(PoisonError::into_inner);
        assert_eq!(*requests, ["POST /api/session"]);
    }

    fn worker(id: &str) -> WorkerId {
        WorkerId::parse(id).unwrap()
    }

    #[test]
    fn a_forgotten_worker_keeps_no_pid() {
        let store = tempfile::tempdir().unwrap();
        let host = OpencodeHost::new(store.path().to_path_buf());
        let pid = AgentPidFile::new(store.path(), "A");
        pid.write(41);
        host.forget(&worker("A"));
        assert_eq!(pid.read(), AgentPidRecord::Cleared);
    }

    #[test]
    fn a_session_gone_at_send_with_no_reported_outcome_is_an_error() {
        assert_eq!(
            session_gone_at_send(None),
            Err("worker has no running opencode session".to_string())
        );
    }

    #[test]
    fn a_session_gone_at_send_keeps_a_reported_interrupt_outcome() {
        assert_eq!(session_gone_at_send(Some(true)), Ok(()));
        assert_eq!(session_gone_at_send(Some(false)), Ok(()));
    }

    #[test]
    fn entry_ids_list_sorted_visible_entries() {
        let store = tempfile::tempdir().unwrap();
        let dir = store.path().join("d");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("B"), "").unwrap();
        fs::write(dir.join("A"), "").unwrap();
        fs::write(dir.join(".tmp"), "").unwrap();
        assert_eq!(entry_ids(store.path(), "d"), vec!["A", "B"]);
        assert!(entry_ids(store.path(), "missing").is_empty());
    }

    fn host_with_prompt(dir: &Path, owner: bool) -> (Arc<OpencodeHost>, HandoffFiles) {
        let host = OpencodeHost::new(dir.to_path_buf());
        let files = host.files(&worker("A"));
        if owner {
            write_file(&files.owner, "").unwrap();
        }
        write_file(&files.prompt.join("0001"), "hello").unwrap();
        (host, files)
    }

    #[test]
    fn a_dead_chats_owner_without_a_session_stays_exited_until_close() {
        let store = tempfile::tempdir().unwrap();
        let files = HandoffFiles::opencode(store.path(), "A");
        write_file(&files.owner, "").unwrap();
        let host = OpencodeHost::new(store.path().to_path_buf());
        assert!(files.owner.exists());
        assert_eq!(exit_scope(store.path(), "A"), Some(Scope::Worker));
        write_file(&files.close, "").unwrap();
        host.poll();
        assert!(!files.owner.exists());
        assert_eq!(exit_scope(store.path(), "A"), None);
    }

    #[test]
    fn a_prompt_with_no_session_leaves_a_lost_marker() {
        let store = tempfile::tempdir().unwrap();
        let (host, files) = host_with_prompt(store.path(), false);
        host.poll();
        assert!(!files.prompt.join("0001").exists());
        assert!(files
            .prompt
            .join(ralph_core::worker::lost_marker_name("0001"))
            .exists());
    }

    #[test]
    fn a_prompt_with_an_owner_but_no_session_leaves_a_lost_marker() {
        let store = tempfile::tempdir().unwrap();
        let (host, files) = host_with_prompt(store.path(), true);
        host.poll();
        assert!(!files.prompt.join("0001").exists());
        assert!(files
            .prompt
            .join(ralph_core::worker::lost_marker_name("0001"))
            .exists());
    }

    #[test]
    fn an_interrupt_with_no_session_reports_gone() {
        let store = tempfile::tempdir().unwrap();
        let host = OpencodeHost::new(store.path().to_path_buf());
        let files = host.files(&worker("A"));
        write_file(&files.interrupt.join("0001"), "stop").unwrap();
        host.poll();
        assert!(!files.interrupt.join("0001").exists());
        assert_eq!(
            fs::read_to_string(files.interrupt_result.join("0001"))
                .ok()
                .as_deref(),
            Some("gone")
        );
    }

    #[cfg(unix)]
    #[test]
    fn opencode_poll_retries_a_failed_give_up_gone_mark() {
        use std::fs::Permissions;
        use std::os::unix::fs::PermissionsExt;

        let store = tempfile::tempdir().unwrap();
        let record = r#"{"session_id":"s","cwd":"/w","model":"m","inbox":"/i"}"#;
        write_file(&HandoffFiles::opencode(store.path(), "A").session, record).unwrap();
        let host = OpencodeHost::new(store.path().to_path_buf());
        let gone_dir = store.path().join(ralph_core::worker::GONE_DIR);
        fs::create_dir_all(&gone_dir).unwrap();
        fs::set_permissions(&gone_dir, Permissions::from_mode(0o500)).unwrap();
        host.give_up();
        fs::set_permissions(&gone_dir, Permissions::from_mode(0o700)).unwrap();
        assert_eq!(exit_scope(store.path(), "A"), None);
        host.poll();
        assert_eq!(exit_scope(store.path(), "A"), Some(Scope::Worker));
    }
}
