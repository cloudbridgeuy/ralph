use crate::acp_log::{drain_stderr, CappedLog, LoggedWrite};
use crate::chat::memory::usage_path;
use crate::chat::skills::read_claude_config;
use crate::codex_worker::pipes::pipe_lines;
use crate::codex_worker::report_exit;
use crate::config::{configured_permission_mode, save_grants, saved_grants, AppConfig};
use crate::cursor_owner::{
    now_secs, report_start_warning, request_ids, sweep_owner, take_answer, worker_ids, write_file,
    write_interrupt_result, write_owner_record,
};
use crate::permission_queue::{host_process_token, PermissionQueue};
use crate::private_file::write_worker_config;
use crate::process_tree::{snapshot_tree, sweep_tree};
use crate::schedule_store::scheduled_tasks;
use crate::subprocess::exited_unreaped;
use crate::transport::stdio::{stop_child, stop_groups};
use crate::warn::{warn, warn_if_err};
use crate::watches::locked;
use crate::worker_changes::WorkerChanges;
use crate::worker_events::{apply_effect, push_event, Events};
use crate::worker_mcp::Inbox;
use crate::worker_shell::spawn_in_shell;
use crate::worker_usage::{record_session_or_warn, UsageSession, UsageTarget};
use crate::workers::contained_write_paths;
use crate::workers::headless::{
    deliver_to_worker, drain_queued, mark_prompt_lost, queued_owner, report_interrupt_gone,
    HeadlessHost, Heartbeat,
};
use ralph_core::claude_leftovers::{
    claude_transcript_path, configured_dir, spawned_claude_dir, CLAUDE_CONFIG_DIR_ENV,
};
use ralph_core::schedule_resume::has_open_run;
use ralph_core::snapshot::WorkerSite;
use ralph_core::stream::user_line;
use ralph_core::worker::{
    acp_mcp_server, activity_path, auto_answer, bind_started_turn, claude_mcp_config,
    claude_turn_signal, cleanup, decode_claude_version, decode_line, deny_line, gone_path,
    headless_claude_args, import_servers, interrupt_lines, join_start_warnings, mcptools_decision,
    permission_response, prompt_failure_report, ready_path, reduce, request_stale, resumed_session,
    shutdown_steps, start_step, start_steps, stuck_permission_report, turn_end_activity,
    turn_lost_at_resume, unattended_claude_answer, usage_seen_path, uuid_v4, worker_config_path,
    Action, ActivityState, ChildProbe, ChildWatch, Classes, ClaudeArgs, ClaudeLine,
    ClaudePermission, ClaudeSession, ExitEvidence, HandoffFiles, HarnessId, HeadlessState,
    InitSignal, Leftover, McptoolsDecision, Pending, PermissionAnswer, PermissionMode, QueuedFacts,
    QueuedWorker, ReadyStep, SessionRecord, ShutdownStep, SpawnRequest, StartFailure, StartFault,
    StartStep, StartupFacts, ThreadSignal, Turns, WorkerEvent, WorkerId, WorkerMarkers, WorkerNow,
    ALLOW_ALWAYS, ATTACHMENTS_DIR, CLAUDE_ANSWER_DIR, CLAUDE_CLOSE_DIR, CLAUDE_COMMAND,
    CLAUDE_GATE, CLAUDE_INTERRUPT_DIR, CLAUDE_OWNER_DIR, CLAUDE_PROMPT_DIR, CLAUDE_SESSION_DIR,
    CLAUDE_SPAWN_DIR,
};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

mod deadline;
mod verify;

pub(crate) use verify::verify;

const READY_SLICE: Duration = Duration::from_millis(100);
const SHUTDOWN_GRACE: Duration = Duration::from_millis(500);
const LOST_TURN: &str = "the turn in flight was lost when the chat exited; prompt it again";

type ClaudeStdin = Mutex<Option<Box<dyn Write + Send>>>;

struct ClaudeReply {
    request_id: String,
    input: Value,
    classes: Classes,
}

struct Shared {
    id: String,
    turns: Mutex<Turns>,
    stdin: ClaudeStdin,
    events: Events,
    permissions: PermissionQueue<ClaudeReply>,
    mode: PermissionMode,
    scheduled: bool,
    store: PathBuf,
    heartbeat: Arc<Heartbeat>,
    markers: WorkerMarkers,
    inbox: Inbox,
    results: PathBuf,
    expected_session: Option<String>,
    turn_seq: AtomicU64,
    closing: AtomicBool,
    exited: AtomicBool,
    finished: AtomicBool,
    usage: Option<HeadlessUsage>,
    changes: Option<WorkerChanges>,
}

struct HeadlessUsage {
    target: UsageTarget,
    session_id: String,
    transcript: PathBuf,
    finished: Mutex<bool>,
}

impl Shared {
    fn record_usage(&self) {
        self.record_usage_then(false);
    }

    fn record_usage_then(&self, finish: bool) {
        let Some(usage) = &self.usage else {
            return;
        };
        let mut finished = locked(&usage.finished);
        if *finished {
            return;
        }
        *finished = finish;
        let session = UsageSession {
            session_id: &usage.session_id,
            transcript: &usage.transcript,
            harness: HarnessId::Claude,
        };
        record_session_or_warn(&usage.target, &session);
    }

    fn drive(&self, step: impl FnOnce(&mut Turns) -> Vec<Action>) {
        let mut turns = locked(&self.turns);
        let actions = step(&mut turns);
        let seq = self.turn_seq.fetch_add(1, Ordering::SeqCst);
        let actions = bind_started_turn(&mut turns, actions, seq);
        self.perform(actions);
    }

    fn accept(&self, text: String) {
        self.drive(|turns| turns.accept(text));
    }

    fn interrupt(&self, text: String, entry: String) {
        self.drive(|turns| turns.interrupt(text, entry.into()));
    }

    fn signal(&self, signal: ThreadSignal) {
        self.drive(|turns| {
            let now = WorkerNow {
                closing: self.closing.load(Ordering::SeqCst),
                last_report_working: self.markers.working.exists(),
            };
            claude_turn_signal(turns, signal, &now)
        });
    }

    fn show_self_started_turn(&self) {
        let turns = locked(&self.turns);
        if turns.is_idle() {
            self.heartbeat.set_state(ActivityState::Running);
        }
    }

    fn send(&self, line: &str) -> Result<(), String> {
        let mut stdin = locked(&self.stdin);
        let stdin = stdin.as_mut().ok_or("claude stdin is closed")?;
        writeln!(stdin, "{line}")
            .and_then(|()| stdin.flush())
            .map_err(|e| format!("could not write to claude: {e}"))
    }

    fn ask_unattended(&self, ask: &ClaudePermission) {
        let at = chrono::Utc::now();
        let Ok(worker) = WorkerId::parse(&self.id) else {
            warn(format!(
                "worker id {} is not valid; its permission was not answered",
                self.id
            ));
            return;
        };
        let answer = unattended_claude_answer(&worker, at, ask);
        if let Some(report) = answer.report {
            warn_if_err(
                self.inbox.post(&report, 0),
                format!("posting the denial of worker {}", self.id),
            );
        }
        self.send(&answer.line).ok();
    }

    fn ask(&self, ask: ClaudePermission) {
        if self.scheduled {
            return self.ask_unattended(&ask);
        }
        match auto_answer(self.mode, saved_grants(&self.store), &ask) {
            Some(line) => {
                self.send(&line).ok();
            }
            None => {
                let classes = match mcptools_decision(&ask) {
                    McptoolsDecision::Elevated(classes) => classes,
                    _ => Classes::default(),
                };
                let reply = ClaudeReply {
                    request_id: ask.content.request_id.clone(),
                    classes,
                    input: ask.input,
                };
                if let Some(refused) = self.permissions.enqueue_unless_refusing(reply, ask.content)
                {
                    self.send(&deny_line(&refused.request_id)).ok();
                }
            }
        }
    }

    fn answer(&self, text: &str) -> Result<(), String> {
        let answer = PermissionAnswer::decode(text)?;
        let (reply, option) = self
            .permissions
            .take_answer(&answer.request_id, &answer.option_id)?;
        if option.option_id == ALLOW_ALWAYS {
            save_grants(&self.store, reply.classes).map_err(warn).ok();
        }
        self.send(&permission_response(
            &reply.request_id,
            &option.option_id,
            &reply.input,
        ))
    }

    fn interrupt_sends(&self, turn_id: &str) -> Vec<String> {
        let pending = self
            .permissions
            .drain_and_refuse()
            .into_iter()
            .map(|reply| reply.request_id)
            .collect::<Vec<_>>();
        interrupt_lines(&pending, turn_id)
    }

    fn perform(&self, actions: Vec<Action>) {
        for action in actions {
            match action {
                Action::Start(text) => {
                    self.send(&user_line(&text)).ok();
                }
                Action::Emit(event) => {
                    match &event {
                        WorkerEvent::TurnStarted => {
                            self.heartbeat.set_state(ActivityState::Running)
                        }
                        WorkerEvent::TurnEnded(end) => {
                            self.permissions.accept_again();
                            self.heartbeat.set_state(turn_end_activity(end));
                            self.record_usage();
                        }
                        _ => {}
                    }
                    push_event(&self.events, event);
                }
                Action::MarkUnreported => {
                    write_file(&self.markers.unreported, "").ok();
                    write_file(&self.markers.waiting, "").ok();
                }
                Action::PostFailure(problem) => {
                    let at = chrono::Utc::now();
                    let agent = HarnessId::Claude.as_str();
                    let report = WorkerId::parse(&self.id)
                        .map(|id| prompt_failure_report(agent, &id, at, &problem));
                    warn_if_err(
                        report
                            .map_err(std::io::Error::other)
                            .and_then(|report| self.inbox.post(&report, 0)),
                        format!("posting the prompt failure of worker {}", self.id),
                    );
                }
                Action::Interrupt(turn_id) => {
                    for line in self.interrupt_sends(&turn_id) {
                        self.send(&line).ok();
                    }
                }
                Action::InterruptResult { entry, outcome } => {
                    write_interrupt_result(&self.results, &entry, outcome);
                }
                Action::Snapshot => {
                    if let Some(changes) = &self.changes {
                        changes.snapshot_turn_or_warn();
                    }
                }
            }
        }
    }

    fn read(&self, lines: mpsc::Receiver<String>, mut ready: Option<mpsc::Sender<InitSignal>>) {
        for line in lines {
            let tools = ralph_core::worker::claude_tool_signals(&line, now_secs());
            self.heartbeat.touch_tools(tools);
            match decode_line(&line) {
                ClaudeLine::Init(status) => {
                    self.show_self_started_turn();
                    let status = status
                        .and_then(|found| resumed_session(self.expected_session.as_deref(), found));
                    if let Some(ready) = ready.take() {
                        ready.send(InitSignal::from(status)).ok();
                    } else if let Err(problem) = status {
                        self.perform(vec![Action::PostFailure(problem)]);
                    }
                }
                ClaudeLine::Signal(signal) => self.signal(signal),
                ClaudeLine::Permission(ask) => self.ask(ask),
                ClaudeLine::Cancel(id) => self.permissions.settle(|reply| reply.request_id == id),
                ClaudeLine::Malformed => {
                    let at = chrono::Utc::now();
                    let report =
                        WorkerId::parse(&self.id).map(|id| stuck_permission_report(&id, at));
                    warn_if_err(
                        report
                            .map_err(std::io::Error::other)
                            .and_then(|report| self.inbox.post(&report, 0)),
                        format!("posting the stuck permission of worker {}", self.id),
                    );
                }
                ClaudeLine::Other => {}
            }
        }
        if let Some(ready) = ready {
            ready.send(InitSignal::StreamClosed).ok();
        }
        self.finish(ExitEvidence::StreamClosed);
    }

    fn finish(&self, evidence: ExitEvidence) {
        if !evidence.is_final() || self.finished.swap(true, Ordering::SeqCst) {
            return;
        }
        self.drive(Turns::process_gone);
        self.record_usage();
        report_exit(
            &self.heartbeat,
            &self.events,
            &self.exited,
            &self.closing,
            "claude exited",
        );
    }
}

fn real_transcript_path(claude_dir: &Path, worktree: &Path, session_id: &str) -> PathBuf {
    let real = worktree
        .canonicalize()
        .unwrap_or_else(|_| worktree.to_path_buf());
    claude_transcript_path(claude_dir, &real.to_string_lossy(), session_id)
}

fn worker_changes(id: &str, store: &Path, request: &SpawnRequest) -> Option<WorkerChanges> {
    if !request.snapshots {
        return None;
    }
    WorkerChanges::open(&WorkerSite {
        store: store.to_path_buf(),
        id: id.to_string(),
        worktree: request.worktree.clone(),
    })
}

fn headless_usage(
    id: &str,
    store: &Path,
    request: &SpawnRequest,
    config: &AppConfig,
    session_id: &str,
) -> Option<HeadlessUsage> {
    let inherited = std::env::var_os(CLAUDE_CONFIG_DIR_ENV).map(PathBuf::from);
    let claude_dir = spawned_claude_dir(
        config.claude.config_dir.as_deref(),
        inherited.as_deref(),
        &dirs::home_dir()?,
        &request.worktree,
    );
    Some(HeadlessUsage {
        target: UsageTarget {
            worker: id.to_string(),
            seen: usage_seen_path(store, id),
            store: Some(store.to_path_buf()),
            usage: usage_path(),
        },
        session_id: session_id.to_string(),
        transcript: real_transcript_path(&claude_dir, &request.worktree, session_id),
        finished: Mutex::default(),
    })
}

fn session_record(
    session_id: &str,
    request: &SpawnRequest,
    store: &Path,
    mode: PermissionMode,
) -> SessionRecord {
    SessionRecord {
        session_id: session_id.to_string(),
        cwd: request.worktree.clone(),
        inbox: request.inbox.clone(),
        store: Some(store.to_path_buf()),
        model: request.model.clone(),
        effort: None,
        permissions: Some(mode),
        scheduled: request.scheduled,
    }
}

struct StartPaths<'a> {
    files: &'a HandoffFiles,
    config: &'a Path,
}

fn remove_leftovers(leftovers: &[Leftover], paths: &StartPaths, mut child: Option<&mut Child>) {
    for leftover in leftovers {
        match leftover {
            Leftover::StopChild => {
                if let Some(child) = child.as_deref_mut() {
                    stop_child(child);
                }
            }
            Leftover::RemoveOwner => {
                fs::remove_file(&paths.files.owner).ok();
            }
            Leftover::RemoveRecord => {
                fs::remove_file(&paths.files.session).ok();
            }
            Leftover::RemoveConfig => {
                fs::remove_file(paths.config).ok();
            }
        }
    }
}

fn write_start_files(
    steps: &[StartStep],
    paths: &StartPaths,
    record: &SessionRecord,
    group: u32,
    mut child: Option<&mut Child>,
) -> Result<(), String> {
    for step in steps {
        let (fault, written) = match step {
            StartStep::WriteOwner => (
                StartFault::OwnerWrite,
                write_owner_record(&paths.files.owner, group, "claude"),
            ),
            StartStep::WriteRecord => (
                StartFault::RecordWrite,
                write_file(&paths.files.session, &record.render())
                    .map_err(|e| format!("could not write the session record: {e}")),
            ),
        };
        if let Err(message) = written {
            remove_leftovers(cleanup(fault), paths, child.as_deref_mut());
            return Err(message);
        }
    }
    Ok(())
}

fn random_bytes() -> Result<[u8; 16], String> {
    let mut bytes = [0u8; 16];
    fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|e| format!("could not read random bytes for the session id: {e}"))?;
    Ok(bytes)
}

fn check_installed_version(inbox: &Path) -> Result<Option<String>, String> {
    let text = crate::version_drift::probe_output(CLAUDE_COMMAND)?;
    let found = decode_claude_version(&text).unwrap_or_default();
    crate::version_drift::gate(&CLAUDE_GATE, found, inbox)
}

struct ClaudeWorker {
    child: Child,
    shared: Arc<Shared>,
    finished: mpsc::Receiver<()>,
    owner: PathBuf,
    state: HeadlessState,
    session: String,
    exit: ChildWatch,
    deadline: Option<Pending>,
}

impl ClaudeWorker {
    fn start(
        id: &str,
        request: &SpawnRequest,
        files: &HandoffFiles,
        resume: Option<&SessionRecord>,
        starting: &Mutex<HashMap<String, u32>>,
    ) -> Result<Self, String> {
        let mut warnings: Vec<String> = check_installed_version(&request.inbox)?
            .into_iter()
            .collect();
        let store = request.inbox.parent().unwrap_or(Path::new("."));
        let server = acp_mcp_server(
            &request.exe,
            id,
            &request.inbox,
            &files.owner,
            request.snapshots.then_some(request.worktree.as_path()),
        );
        let config = AppConfig::load().map_err(|e| format!("could not load config: {e}"))?;
        let imported = import_servers(
            &read_claude_config(config.claude.config_dir.as_deref()),
            &config.chat.mcp_servers,
        );
        warnings.extend(imported.warnings);
        if let Some(warning) = join_start_warnings(&warnings) {
            report_start_warning(warning, Some(&files.warning));
        }
        let contained = request
            .scheduled
            .then(|| contained_write_paths(&request.worktree))
            .transpose()?;
        let copied: Vec<String> = imported.servers.keys().cloned().collect();
        let mcp_path =
            write_worker_config(store, id, &imported.servers, &claude_mcp_config(&server))
                .map_err(|e| format!("could not write the worker MCP config: {e}"))?;
        let attachments = store.join(ATTACHMENTS_DIR);
        let mode = resume
            .and_then(|record| record.permissions)
            .unwrap_or_else(|| {
                configured_permission_mode("claude", |config| config.claude.permissions_setting())
            });
        let new_id;
        let session = match resume {
            Some(record) => ClaudeSession::Resume(&record.session_id),
            None => {
                new_id = uuid_v4(random_bytes()?);
                ClaudeSession::New(&new_id)
            }
        };
        let expected_session = match session {
            ClaudeSession::New(id) | ClaudeSession::Resume(id) => id.to_string(),
        };
        let options = ClaudeArgs {
            model: request.model.as_deref(),
            mcp_config: &mcp_path.to_string_lossy(),
            attachments: &attachments,
            mode,
            session,
            copied: &copied,
        };
        let args = headless_claude_args(&options, contained.as_ref());
        let paths = StartPaths {
            files,
            config: &mcp_path,
        };
        let inbox_root = fs::canonicalize(store).map_err(|e| {
            remove_leftovers(cleanup(StartFault::SpawnFailed), &paths, None);
            e.to_string()
        })?;
        let mut command = Command::new(CLAUDE_COMMAND);
        command
            .args(args)
            .current_dir(&request.worktree)
            .envs([ralph_core::worker::inbox_env(&inbox_root)]);
        let config_dir = configured_dir(
            config.claude.config_dir.as_deref(),
            dirs::home_dir().as_deref(),
        );
        if let Some(dir) = config_dir {
            command.env(CLAUDE_CONFIG_DIR_ENV, dir);
        }
        if let Some(paths) = &contained {
            command.env("TMPDIR", &paths.scratch);
        }
        let (mut child, stdin, stdout, stderr) = spawn_in_shell(command).map_err(|e| {
            remove_leftovers(cleanup(StartFault::SpawnFailed), &paths, None);
            format!("could not start `{CLAUDE_COMMAND}`: {e}")
        })?;
        locked(starting).insert(id.to_string(), child.id());
        let log = CappedLog::new(Some(store), id);
        drain_stderr(stderr, Arc::clone(&log));
        let markers = WorkerMarkers::new(store, id);
        let heartbeat = Heartbeat::new(markers.activity.clone(), markers.gone.clone());
        heartbeat.clear();
        let (lines, finished) = pipe_lines(stdout, &log);
        let events = Events::default();
        let shared = Arc::new(Shared {
            id: id.to_string(),
            turns: Mutex::new(Turns::default()),
            stdin: Mutex::new(Some(Box::new(LoggedWrite {
                inner: stdin,
                log: Arc::clone(&log),
                tag: "in",
            }))),
            permissions: PermissionQueue::new(
                host_process_token(),
                id.to_string(),
                Inbox::new(request.inbox.clone()),
                Arc::clone(&events),
            ),
            mode,
            scheduled: request.scheduled,
            store: store.to_path_buf(),
            events,
            heartbeat,
            markers,
            inbox: Inbox::new(request.inbox.clone()),
            results: files.interrupt_result.clone(),
            expected_session: Some(expected_session.clone()),
            turn_seq: AtomicU64::new(0),
            closing: AtomicBool::new(false),
            exited: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            usage: headless_usage(id, store, request, &config, &expected_session),
            changes: worker_changes(id, store, request),
        });
        let fresh;
        let record = match resume {
            Some(record) => record,
            None => {
                fresh = session_record(&expected_session, request, store, mode);
                &fresh
            }
        };
        write_start_files(
            start_steps(&session),
            &paths,
            record,
            child.id(),
            Some(&mut child),
        )?;
        let mut worker = Self {
            child,
            shared: Arc::clone(&shared),
            finished,
            owner: files.owner.clone(),
            state: HeadlessState::default(),
            session: String::new(),
            exit: ChildWatch::default(),
            deadline: None,
        };
        let (ready_tx, ready) = mpsc::channel();
        let reader = Arc::clone(&shared);
        let waits = resume.is_none().then_some(ready_tx);
        thread::spawn(move || reader.read(lines, waits));
        let session = match resume {
            Some(record) => Ok(record.session_id.clone()),
            None => {
                shared.accept(request.prompt());
                worker
                    .await_ready(&ready)
                    .map_err(|failure| failure.to_string())
            }
        };
        let session = session.inspect_err(|_| {
            worker.terminate();
            remove_leftovers(cleanup(StartFault::InitFailed), &paths, None);
        })?;
        worker.session = session;
        Ok(worker)
    }

    fn await_ready(&mut self, ready: &mpsc::Receiver<InitSignal>) -> Result<String, StartFailure> {
        let began = Instant::now();
        loop {
            let init = match ready.recv_timeout(READY_SLICE) {
                Ok(signal) => Some(signal),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => Some(InitSignal::StreamClosed),
            };
            let facts = StartupFacts {
                init,
                child: self.child_evidence(),
                waited: began.elapsed(),
            };
            match start_step(facts) {
                ReadyStep::Wait => {}
                ReadyStep::Ready(session) => return Ok(session.into_id()),
                ReadyStep::Fail(failure) => return Err(failure),
            }
        }
    }

    fn child_evidence(&mut self) -> Option<ExitEvidence> {
        let probe = if exited_unreaped(&self.child) {
            ChildProbe::ExitedUnreaped
        } else {
            ChildProbe::Running
        };
        let now = Instant::now();
        self.exit = self.exit.observe(probe, now);
        self.exit.evidence(now)
    }

    fn observe_exit(&mut self) {
        if let Some(evidence) = self.child_evidence() {
            self.shared.finish(evidence);
        }
        self.shared.heartbeat.retry_gone();
    }

    fn apply_events(&mut self) {
        let events = std::mem::take(&mut *locked(&self.shared.events));
        for event in events {
            let (state, effects) = reduce(&self.state, &event);
            self.state = state;
            for effect in &effects {
                apply_effect(&self.shared.markers, effect);
            }
        }
    }

    fn terminate(&mut self) {
        if self.shared.closing.swap(true, Ordering::SeqCst) {
            return;
        }
        self.shared.permissions.drain();
        let tree = snapshot_tree(self.child.id());
        locked(&self.shared.stdin).take();
        self.finished.recv_timeout(SHUTDOWN_GRACE).ok();
        stop_child(&mut self.child);
        sweep_tree(&tree);
        drop(locked(&self.shared.turns));
        release_owner(&self.shared, &self.owner);
    }
}

fn release_owner(shared: &Shared, owner: &Path) {
    shared.record_usage_then(true);
    fs::remove_file(owner).ok();
}

impl Drop for ClaudeWorker {
    fn drop(&mut self) {
        self.terminate();
    }
}

pub(crate) struct ClaudeHost {
    store_dir: PathBuf,
    workers: Mutex<HashMap<WorkerId, ClaudeWorker>>,
    starting: Mutex<HashMap<String, u32>>,
    closed: AtomicBool,
    notice: crate::workers::headless::ResumeNotice,
}

impl ClaudeHost {
    #[cfg(test)]
    pub(crate) fn new(store_dir: PathBuf) -> Arc<Self> {
        Self::with_notice(store_dir, Arc::new(|message| crate::warn::notice(message)))
    }

    pub(crate) fn with_notice(
        store_dir: PathBuf,
        notice: crate::workers::headless::ResumeNotice,
    ) -> Arc<Self> {
        for id in request_ids(&store_dir, CLAUDE_OWNER_DIR) {
            sweep_owner(&HandoffFiles::claude(&store_dir, &id));
        }
        Arc::new(Self {
            store_dir,
            workers: Mutex::new(HashMap::new()),
            starting: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
            notice,
        })
    }

    fn files(&self, id: &str) -> HandoffFiles {
        HandoffFiles::claude(&self.store_dir, id)
    }

    fn queued_facts(&self, id: &str) -> QueuedFacts {
        let worker = match locked(&self.workers).get(id) {
            None => QueuedWorker::Absent,
            Some(worker) if worker.shared.exited.load(Ordering::SeqCst) => QueuedWorker::Exited,
            Some(_) => QueuedWorker::Alive,
        };
        QueuedFacts {
            worker,
            starting: locked(&self.starting).contains_key(id),
            owner: queued_owner(&self.files(id).owner),
        }
    }

    fn deliver_queued(
        &self,
        id: &str,
        dir: fn(&HandoffFiles) -> &PathBuf,
        deliver: fn(&Shared, String, String),
        lost: fn(&HandoffFiles, &Path),
    ) {
        let files = self.files(id);
        drain_queued(
            dir(&files),
            || self.queued_facts(id),
            |text, name| {
                let worker = locked(&self.workers).get(id).map(|w| Arc::clone(&w.shared));
                deliver_to_worker(worker, "claude", |shared| {
                    deliver(&shared, text, name.to_string());
                    Ok(())
                })
            },
            |entry| lost(&files, entry),
        );
    }

    fn answer(&self, id: &str) {
        take_answer(&self.files(id), |text| {
            let worker = locked(&self.workers).get(id).map(|w| Arc::clone(&w.shared));
            worker
                .ok_or_else(|| "worker has no running claude process".to_string())
                .and_then(|shared| shared.answer(text))
        });
    }

    fn close(&self, id: &str) {
        let removed = locked(&self.workers).remove(id);
        if let Some(mut worker) = removed {
            worker.terminate();
            push_event(&worker.shared.events, WorkerEvent::Closed);
            worker.apply_events();
        }
        self.forget(id);
        let files = self.files(id);
        fs::remove_file(ready_path(&self.store_dir, id)).ok();
        fs::remove_file(&files.session).ok();
        fs::remove_file(&files.close).ok();
    }

    fn forget(&self, id: &str) {
        let files = self.files(id);
        fs::remove_file(&files.owner).ok();
        fs::remove_dir_all(&files.prompt).ok();
        fs::remove_file(activity_path(&self.store_dir, id)).ok();
        fs::remove_file(gone_path(&self.store_dir, id)).ok();
    }

    fn spawn(&self, id: &str) {
        let files = self.files(id);
        let request = fs::read_to_string(&files.spawn)
            .ok()
            .and_then(|text| serde_json::from_str::<SpawnRequest>(&text).ok());
        let Some(request) = request.filter(|r| !request_stale(r.at, now_secs())) else {
            fs::remove_file(&files.spawn).ok();
            return;
        };
        let Ok(key) = WorkerId::parse(id) else {
            self.fail(id, "worker id is not a dashed token");
            return;
        };
        if locked(&self.workers).contains_key(id) {
            self.fail(id, "worker is already running");
            return;
        }
        match self.launch(id, &request, None) {
            Ok(worker) => self.adopt(&key, worker, &request),
            Err(message) => self.fail(id, &message),
        }
    }

    fn launch(
        &self,
        id: &str,
        request: &SpawnRequest,
        resume: Option<&SessionRecord>,
    ) -> Result<ClaudeWorker, String> {
        let started = ClaudeWorker::start(id, request, &self.files(id), resume, &self.starting);
        locked(&self.starting).remove(id);
        started
    }

    fn adopt(&self, key: &WorkerId, worker: ClaudeWorker, request: &SpawnRequest) {
        let id = key.as_str();
        let files = self.files(id);
        let claimed = !self.closed.load(Ordering::SeqCst)
            && fs::remove_file(&files.spawn).is_ok()
            && write_file(&ready_path(&self.store_dir, id), "").is_ok();
        if claimed {
            let record = session_record(
                &worker.session,
                request,
                &self.store_dir,
                worker.shared.mode,
            );
            write_file(&files.session, &record.render()).ok();
            locked(&self.workers).insert(key.clone(), worker);
        } else {
            drop(worker);
            fs::remove_file(ready_path(&self.store_dir, id)).ok();
            let config = worker_config_path(&self.store_dir, id);
            let paths = StartPaths {
                files: &files,
                config: &config,
            };
            remove_leftovers(cleanup(StartFault::NotAdopted), &paths, None);
        }
    }

    fn fail(&self, id: &str, message: &str) {
        let files = self.files(id);
        write_file(&files.error, message).ok();
        fs::remove_file(&files.spawn).ok();
    }
}

impl HeadlessHost for ClaudeHost {
    fn resume(&self) {
        for key in worker_ids(&self.store_dir, CLAUDE_SESSION_DIR) {
            let activity = fs::read_to_string(activity_path(&self.store_dir, key.as_str())).ok();
            let tasks = scheduled_tasks(&self.store_dir);
            let finishes = has_open_run(&tasks, &key);
            let lost = turn_lost_at_resume(activity.as_deref()) && !finishes;
            if let Ok(worker) = self.resume_one(&key) {
                if lost {
                    worker
                        .shared
                        .perform(vec![Action::PostFailure(LOST_TURN.to_string())]);
                }
                locked(&self.workers).insert(key, worker);
            }
        }
    }

    fn poll(&self) -> bool {
        if self.closed.load(Ordering::SeqCst) {
            return false;
        }
        for worker in locked(&self.workers).values_mut() {
            worker.observe_exit();
            worker.apply_events();
        }
        self.escalate_due();
        for id in request_ids(&self.store_dir, CLAUDE_CLOSE_DIR) {
            self.close(&id);
        }
        for id in request_ids(&self.store_dir, CLAUDE_ANSWER_DIR) {
            self.answer(&id);
        }
        for id in request_ids(&self.store_dir, CLAUDE_PROMPT_DIR) {
            self.deliver_queued(
                &id,
                |files| &files.prompt,
                |shared, text, _| shared.accept(text),
                |_, entry| mark_prompt_lost(entry),
            );
        }
        for id in request_ids(&self.store_dir, CLAUDE_INTERRUPT_DIR) {
            self.deliver_queued(
                &id,
                |files| &files.interrupt,
                |shared, text, entry| shared.interrupt(text, entry),
                |files, entry| report_interrupt_gone(&files.interrupt_result, entry),
            );
        }
        for id in request_ids(&self.store_dir, CLAUDE_SPAWN_DIR) {
            self.spawn(&id);
        }
        true
    }

    fn shutdown(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let drained: Vec<(WorkerId, ClaudeWorker)> = locked(&self.workers).drain().collect();
        let tasks = scheduled_tasks(&self.store_dir);
        for (id, mut worker) in drained {
            let finishes = has_open_run(&tasks, &id);
            let lost = worker.shared.heartbeat.running() && !finishes;
            for step in shutdown_steps(lost) {
                match step {
                    ShutdownStep::PostLostTurn => worker
                        .shared
                        .perform(vec![Action::PostFailure(LOST_TURN.to_string())]),
                    ShutdownStep::ClearActivity => worker.shared.heartbeat.clear(),
                    ShutdownStep::Stop => worker.terminate(),
                    ShutdownStep::Forget => self.forget(id.as_str()),
                }
            }
        }
        let starting: Vec<(String, u32)> = locked(&self.starting).drain().collect();
        if starting.is_empty() {
            return;
        }
        let groups: Vec<u32> = starting.iter().map(|(_, group)| *group).collect();
        stop_groups(&groups, SHUTDOWN_GRACE, || true);
        for (id, _) in &starting {
            self.forget(id);
        }
    }
}

#[cfg(test)]
#[path = "claude_worker_tests.rs"]
mod tests;
