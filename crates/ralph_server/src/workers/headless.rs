use crate::acp_worker::CursorHost;
use crate::chat::socket::SocketFiles;
use crate::claude_worker::ClaudeHost;
use crate::codex_worker::CodexHost;
use crate::cursor_owner::{
    now_secs, queued_entries, write_file, write_file_atomic, write_interrupt_result, SessionOwner,
};
use crate::opencode_worker::OpencodeHost;
use crate::warn::warn;
use crate::watches::Watches;
use ralph_core::worker::{
    lost_marker_name, queued_disposition, tool_path, ActivityMark, ActivityState, ExitMark,
    InterruptOutcome, Notice, Queued, QueuedFacts, QueuedOwner, Scope, ToolSignal, ToolsInFlight,
    ACTIVITY_DIR,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Once, PoisonError};

/// A chat's host, not an individual worker. One host may own many workers.
pub trait HeadlessHost: Send + Sync {
    /// Resume persisted workers or supervise shared resources on a dedicated thread.
    fn resume(&self);

    /// Process queued worker requests. False ends the poller after chat shutdown.
    fn poll(&self) -> bool;

    /// Stop the entire host at chat exit, never when one worker closes or reports.
    fn shutdown(&self);
}

pub(crate) struct Heartbeat {
    activity: PathBuf,
    gone: PathBuf,
    tool: PathBuf,
    last: Mutex<ActivityMark>,
    tools: Mutex<ToolsInFlight>,
    pending_gone: Mutex<Option<ExitMark>>,
}

impl Heartbeat {
    pub(crate) fn new(activity: PathBuf, gone: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            tool: tool_beside(&activity),
            activity,
            gone,
            last: Mutex::new(ActivityMark {
                at: 0,
                state: ActivityState::Idle,
            }),
            tools: Mutex::default(),
            pending_gone: Mutex::default(),
        })
    }

    pub(crate) fn clear(&self) {
        *self
            .pending_gone
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        fs::remove_file(&self.activity).ok();
        fs::remove_file(&self.gone).ok();
        self.close_tools();
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = ActivityMark {
            at: 0,
            state: ActivityState::Idle,
        };
    }

    pub(crate) fn touch(&self) {
        self.write(now_secs(), None);
    }

    pub(crate) fn touch_at(&self, at: u64) {
        self.write(at, None);
    }

    pub(crate) fn set_state(&self, state: ActivityState) {
        if state != ActivityState::Running {
            self.close_tools();
        }
        self.write(now_secs(), Some(state));
    }

    pub(crate) fn running(&self) -> bool {
        self.last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .busy()
    }

    pub(crate) fn gone(&self, scope: &Scope, reason: &str) {
        let mark = ExitMark {
            scope: scope.clone(),
            reason: reason.to_string(),
            notice: Notice::Pending,
        };
        let mut pending = self
            .pending_gone
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match write_file_atomic(&self.gone, &mark.render()) {
            Ok(()) => *pending = None,
            Err(error) => {
                warn(format!(
                    "writing exit mark {}: {error}",
                    self.gone.display()
                ));
                *pending = Some(mark);
            }
        }
    }

    pub(crate) fn retry_gone(&self) {
        let mut pending = self
            .pending_gone
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if pending
            .as_ref()
            .is_some_and(|mark| write_file_atomic(&self.gone, &mark.render()).is_ok())
        {
            *pending = None;
        }
    }

    pub(crate) fn touch_tools(&self, signals: Vec<ToolSignal>) {
        self.touch();
        if signals.is_empty() {
            return;
        }
        let mut tools = self.tools.lock().unwrap_or_else(PoisonError::into_inner);
        let next = signals
            .into_iter()
            .fold(tools.clone(), ToolsInFlight::apply);
        if next != *tools {
            match next.mark() {
                Some(mark) => write_file(&self.tool, &mark.render()).ok(),
                None => fs::remove_file(&self.tool).ok(),
            };
            *tools = next;
        }
    }

    fn close_tools(&self) {
        let mut tools = self.tools.lock().unwrap_or_else(PoisonError::into_inner);
        *tools = ToolsInFlight::default();
        fs::remove_file(&self.tool).ok();
    }

    pub(crate) fn clear_gone(&self) {
        *self
            .pending_gone
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        fs::remove_file(&self.gone).ok();
    }

    fn write(&self, at: u64, state: Option<ActivityState>) {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let next = ActivityMark {
            at,
            state: state.unwrap_or(last.state),
        };
        if next != *last {
            write_file(&self.activity, &next.render()).ok();
            *last = next;
        }
    }
}

fn tool_beside(activity: &Path) -> PathBuf {
    let filed = activity
        .parent()
        .filter(|dir| dir.ends_with(ACTIVITY_DIR))
        .and_then(Path::parent);
    match (filed, activity.file_name()) {
        (Some(store), Some(id)) => tool_path(store, &id.to_string_lossy()),
        _ => activity.with_extension("tool"),
    }
}

#[cfg(test)]
pub(crate) fn install_stub(dir: &Path, name: &str, script: &str, fixture: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).ok();
    let stub = bin.join(name);
    fs::write(&stub, script).ok();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).ok();
    fs::write(bin.join(format!("{name}.jsonl")), fixture).ok();
    format!("{}:/usr/bin:/bin", bin.display())
}

pub(crate) fn queued_owner(owner: &Path) -> QueuedOwner {
    fs::read_to_string(owner).map_or(QueuedOwner::Missing, |_| QueuedOwner::Present)
}

pub(crate) fn mark_prompt_lost(entry: &Path) {
    if let Some(name) = entry.file_name() {
        let marker = entry.with_file_name(lost_marker_name(&name.to_string_lossy()));
        fs::rename(entry, marker).ok();
    }
}

pub(crate) fn report_interrupt_gone(results: &Path, entry: &Path) {
    if let Some(name) = entry.file_name() {
        write_interrupt_result(results, &name.to_string_lossy(), InterruptOutcome::Gone);
    }
    fs::remove_file(entry).ok();
}

pub(crate) fn deliver_to_worker<W>(
    worker: Option<W>,
    agent: &str,
    deliver: impl FnOnce(W) -> Result<(), String>,
) -> Result<(), String> {
    worker.map_or_else(
        || Err(format!("worker has no running {agent} agent")),
        deliver,
    )
}

pub(crate) fn drain_queued(
    dir: &Path,
    facts: impl Fn() -> QueuedFacts,
    mut deliver: impl FnMut(String, &str) -> Result<(), String>,
    lost: impl Fn(&Path),
) {
    for entry in queued_entries(dir) {
        let name = entry
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let delivered = match queued_disposition(&facts()) {
            Queued::Hold => continue,
            Queued::Lost => Err(None),
            Queued::Deliver => match fs::read_to_string(&entry) {
                Ok(text) => deliver(text, &name).map_err(Some),
                Err(_) => Ok(()),
            },
        };
        match delivered {
            Ok(()) => {
                fs::remove_file(&entry).ok();
            }
            Err(message) => {
                if let Some(message) = message {
                    warn(message);
                }
                lost(&entry);
            }
        }
    }
}

pub type ResumeNotice = Arc<dyn Fn(&str) + Send + Sync>;

pub struct HeadlessShutdown {
    hosts: Vec<Arc<dyn HeadlessHost>>,
    stopped: Once,
    _session: SessionOwner,
}

impl HeadlessShutdown {
    pub fn new(store_dir: PathBuf) -> Self {
        Self::with_notice(store_dir, Arc::new(|message| crate::warn::notice(message)))
    }

    pub fn with_notice(store_dir: PathBuf, notice: ResumeNotice) -> Self {
        let hosts: Vec<Arc<dyn HeadlessHost>> = vec![
            CursorHost::new(store_dir.clone()),
            CursorHost::agy(store_dir.clone()),
            OpencodeHost::new(store_dir.clone()),
            CodexHost::with_notice(store_dir.clone(), notice.clone()),
            ClaudeHost::with_notice(store_dir.clone(), notice),
        ];
        Self::with_hosts(store_dir, hosts)
    }

    pub fn with_hosts(store_dir: PathBuf, hosts: Vec<Arc<dyn HeadlessHost>>) -> Self {
        let session = SessionOwner::open(&store_dir);
        Self {
            hosts,
            stopped: Once::new(),
            _session: session,
        }
    }

    pub fn hosts(&self) -> &[Arc<dyn HeadlessHost>] {
        &self.hosts
    }

    pub fn shutdown(&self) {
        self.stopped.call_once(|| {
            std::thread::scope(|scope| {
                for host in &self.hosts {
                    scope.spawn(|| host.shutdown());
                }
            });
        });
    }
}

impl Drop for HeadlessShutdown {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub struct ExitCleanup {
    watches: Watches,
    hosts: Vec<Arc<dyn HeadlessHost>>,
    socket: SocketFiles,
}

impl ExitCleanup {
    pub fn new(watches: Watches, headless: &HeadlessShutdown, socket: SocketFiles) -> Self {
        Self {
            watches,
            hosts: headless.hosts.clone(),
            socket,
        }
    }

    pub fn run(&self) {
        self.watches.kill_all();
        for host in &self.hosts {
            host.shutdown();
        }
        self.socket.remove();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct FakeHost {
        resumed: AtomicUsize,
        polls: AtomicUsize,
        shutdowns: AtomicUsize,
    }

    impl HeadlessHost for FakeHost {
        fn resume(&self) {
            self.resumed.fetch_add(1, Ordering::SeqCst);
        }

        fn poll(&self) -> bool {
            self.polls.fetch_add(1, Ordering::SeqCst);
            self.shutdowns.load(Ordering::SeqCst) == 0
        }

        fn shutdown(&self) {
            self.shutdowns.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn hosts_are_polled_through_the_trait_and_shutdown_only_by_the_exit_guard() {
        let cursor = Arc::new(FakeHost::default());
        let opencode = Arc::new(FakeHost::default());
        let unopened = tempfile::tempdir().unwrap().path().join("gone");
        let guard = HeadlessShutdown::with_hosts(unopened, vec![cursor.clone(), opencode.clone()]);
        for host in guard.hosts() {
            host.resume();
            assert!(host.poll());
            assert!(host.poll());
        }
        for host in [&cursor, &opencode] {
            assert_eq!(host.resumed.load(Ordering::SeqCst), 1);
            assert_eq!(host.polls.load(Ordering::SeqCst), 2);
            assert_eq!(host.shutdowns.load(Ordering::SeqCst), 0);
        }
        drop(guard);
        for host in [cursor, opencode] {
            assert_eq!(host.shutdowns.load(Ordering::SeqCst), 1);
            assert!(!host.poll());
        }
    }

    struct GatedHost {
        entered: std::sync::mpsc::SyncSender<()>,
        release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
        shutdowns: AtomicUsize,
    }

    impl HeadlessHost for GatedHost {
        fn resume(&self) {}
        fn poll(&self) -> bool {
            self.shutdowns.load(Ordering::SeqCst) == 0
        }
        fn shutdown(&self) {
            self.shutdowns.fetch_add(1, Ordering::SeqCst);
            let _ = self.entered.send(());
            if let Some(rx) = self.release.lock().unwrap().take() {
                let _ = rx.recv_timeout(std::time::Duration::from_secs(2));
            }
        }
    }

    #[test]
    fn explicit_shutdown_runs_hosts_once_and_drop_is_a_noop() {
        let first = Arc::new(FakeHost::default());
        let second = Arc::new(FakeHost::default());
        let unopened = tempfile::tempdir().unwrap().path().join("gone");
        let guard = HeadlessShutdown::with_hosts(unopened, vec![first.clone(), second.clone()]);
        guard.shutdown();
        for host in [&first, &second] {
            assert_eq!(host.shutdowns.load(Ordering::SeqCst), 1);
        }
        guard.shutdown();
        drop(guard);
        for host in [first, second] {
            assert_eq!(host.shutdowns.load(Ordering::SeqCst), 1);
        }
    }

    #[test]
    fn concurrent_shutdown_callers_wait_for_hosts_to_finish() {
        let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel(1);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
        let host = Arc::new(GatedHost {
            entered: entered_tx,
            release: Mutex::new(Some(release_rx)),
            shutdowns: AtomicUsize::new(0),
        });
        let unopened = tempfile::tempdir().unwrap().path().join("gone");
        let guard = Arc::new(HeadlessShutdown::with_hosts(unopened, vec![host.clone()]));
        let (done_b_tx, done_b_rx) = std::sync::mpsc::sync_channel(1);
        let g1 = Arc::clone(&guard);
        let t1 = std::thread::spawn(move || g1.shutdown());
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let g2 = Arc::clone(&guard);
        let t2 = std::thread::spawn(move || {
            g2.shutdown();
            let _ = done_b_tx.send(());
        });
        // Caller B must remain blocked until host shutdown completes.
        assert!(done_b_rx
            .recv_timeout(std::time::Duration::from_millis(50))
            .is_err());
        release_tx.send(()).unwrap();
        t1.join().unwrap();
        t2.join().unwrap();
        done_b_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        assert_eq!(host.shutdowns.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn parallel_shutdown_runs_hosts_simultaneously() {
        let (a_in_tx, a_in_rx) = std::sync::mpsc::sync_channel(1);
        let (b_in_tx, b_in_rx) = std::sync::mpsc::sync_channel(1);
        let a_saw_b = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let b_saw_a = Arc::new(std::sync::atomic::AtomicBool::new(false));

        struct RendezvousHost {
            signal: std::sync::mpsc::SyncSender<()>,
            wait: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
            matched: Arc<std::sync::atomic::AtomicBool>,
        }
        impl HeadlessHost for RendezvousHost {
            fn resume(&self) {}
            fn poll(&self) -> bool {
                false
            }
            fn shutdown(&self) {
                let _ = self.signal.send(());
                if let Some(rx) = self.wait.lock().unwrap().take() {
                    if rx.recv_timeout(std::time::Duration::from_secs(2)).is_ok() {
                        self.matched.store(true, Ordering::SeqCst);
                    }
                }
            }
        }

        let host_a = Arc::new(RendezvousHost {
            signal: a_in_tx,
            wait: Mutex::new(Some(b_in_rx)),
            matched: Arc::clone(&a_saw_b),
        });
        let host_b = Arc::new(RendezvousHost {
            signal: b_in_tx,
            wait: Mutex::new(Some(a_in_rx)),
            matched: Arc::clone(&b_saw_a),
        });
        let unopened = tempfile::tempdir().unwrap().path().join("gone");
        let guard = HeadlessShutdown::with_hosts(unopened, vec![host_a, host_b]);
        guard.shutdown();
        assert!(a_saw_b.load(Ordering::SeqCst));
        assert!(b_saw_a.load(Ordering::SeqCst));
    }

    #[test]
    fn a_failed_delivery_leaves_a_lost_marker() {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("0001");
        write_file(&entry, "hello").unwrap();
        let alive = || QueuedFacts {
            worker: ralph_core::worker::QueuedWorker::Alive,
            starting: false,
            owner: QueuedOwner::Present,
        };
        drain_queued(
            dir.path(),
            alive,
            |_, _| Err("closed".to_string()),
            mark_prompt_lost,
        );
        assert!(!entry.exists());
        assert!(dir.path().join(lost_marker_name("0001")).exists());
    }

    fn alive() -> QueuedFacts {
        QueuedFacts {
            worker: ralph_core::worker::QueuedWorker::Alive,
            starting: false,
            owner: QueuedOwner::Present,
        }
    }

    fn no_worker() -> Result<(), String> {
        deliver_to_worker(None::<()>, "codex", |()| Ok(()))
    }

    #[test]
    fn a_missing_worker_is_an_error() {
        assert_eq!(
            no_worker(),
            Err("worker has no running codex agent".to_string())
        );
    }

    #[test]
    fn a_present_worker_returns_what_delivery_returned() {
        let failed = deliver_to_worker(Some(()), "codex", |()| Err("closed".to_string()));
        assert_eq!(failed, Err("closed".to_string()));
    }

    #[test]
    fn a_prompt_whose_worker_is_gone_at_delivery_leaves_a_lost_marker() {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("0001");
        write_file(&entry, "hello").unwrap();
        drain_queued(dir.path(), alive, |_, _| no_worker(), mark_prompt_lost);
        assert!(!entry.exists());
        assert!(dir.path().join(lost_marker_name("0001")).exists());
    }

    #[test]
    fn an_interrupt_whose_worker_is_gone_at_delivery_reports_gone() {
        let dir = tempfile::tempdir().unwrap();
        let queue = dir.path().join("interrupt");
        let results = dir.path().join("result");
        let entry = queue.join("0001");
        write_file(&entry, "stop").unwrap();
        drain_queued(
            &queue,
            alive,
            |_, _| no_worker(),
            |entry| report_interrupt_gone(&results, entry),
        );
        assert!(!entry.exists());
        assert_eq!(
            fs::read_to_string(results.join("0001")).ok().as_deref(),
            Some("gone")
        );
    }

    #[test]
    fn a_new_turn_clears_the_exit_mark() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("gone").join("A");
        let heartbeat = Heartbeat::new(dir.path().join("activity").join("A"), gone.clone());
        heartbeat.gone(&Scope::Worker, "cursor-agent -p exited without a result");
        assert!(gone.exists());
        heartbeat.clear_gone();
        assert!(!gone.exists());
    }

    #[cfg(unix)]
    #[test]
    fn heartbeat_retries_a_failed_gone_write_until_it_lands() {
        use std::fs::Permissions;
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let gone_dir = dir.path().join("gone");
        fs::create_dir_all(&gone_dir).unwrap();
        let gone = gone_dir.join("A");
        let heartbeat = Heartbeat::new(dir.path().join("activity").join("A"), gone.clone());
        fs::set_permissions(&gone_dir, Permissions::from_mode(0o500)).unwrap();
        heartbeat.gone(&Scope::Worker, "agent exited");
        heartbeat.retry_gone();
        let written_while_blocked = gone.exists();
        fs::set_permissions(&gone_dir, Permissions::from_mode(0o700)).unwrap();
        assert!(!written_while_blocked);
        heartbeat.retry_gone();
        assert_eq!(fs::read_to_string(&gone).unwrap(), "agent exited");
        fs::remove_file(&gone).unwrap();
        heartbeat.retry_gone();
        assert!(!gone.exists());
    }

    #[cfg(unix)]
    #[test]
    fn clear_and_clear_gone_cancel_a_pending_gone_retry() {
        use std::fs::Permissions;
        use std::os::unix::fs::PermissionsExt;

        for use_clear in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let gone_dir = dir.path().join("gone");
            fs::create_dir_all(&gone_dir).unwrap();
            let gone = gone_dir.join("A");
            let heartbeat = Heartbeat::new(dir.path().join("activity").join("A"), gone.clone());
            fs::set_permissions(&gone_dir, Permissions::from_mode(0o500)).unwrap();
            heartbeat.gone(&Scope::Worker, "agent exited");
            fs::set_permissions(&gone_dir, Permissions::from_mode(0o700)).unwrap();
            if use_clear {
                heartbeat.clear();
            } else {
                heartbeat.clear_gone();
            }
            heartbeat.retry_gone();
            assert!(!gone.exists(), "use_clear={use_clear}");
        }
    }

    #[test]
    fn a_failed_turn_end_writes_failed_and_is_not_busy() {
        let dir = tempfile::tempdir().unwrap();
        let activity = dir.path().join("activity").join("A");
        let heartbeat = Heartbeat::new(activity.clone(), dir.path().join("gone"));
        heartbeat.set_state(ActivityState::Running);
        assert!(heartbeat.running());
        heartbeat.set_state(ActivityState::Failed);
        assert!(!heartbeat.running());
        let text = fs::read_to_string(activity).unwrap();
        assert_eq!(
            ActivityMark::parse(&text).map(|m| m.state),
            Some(ActivityState::Failed)
        );
    }

    fn bash_started(id: &str) -> ToolSignal {
        ToolSignal::Started {
            id: ralph_core::stream::ToolCallId::parse(id).unwrap(),
            name: ralph_core::stream::ToolName::parse_wire("Bash"),
            at: 7,
        }
    }

    #[test]
    fn heartbeat_turn_end_removes_tool_mark() {
        let dir = tempfile::tempdir().unwrap();
        let activity = dir.path().join("activity").join("A");
        let tool = dir.path().join("tool").join("A");
        for end in [
            ActivityState::Idle,
            ActivityState::Failed,
            ActivityState::Background,
        ] {
            let heartbeat = Heartbeat::new(activity.clone(), dir.path().join("gone"));
            heartbeat.set_state(ActivityState::Running);
            heartbeat.touch_tools(vec![bash_started("t1")]);
            assert_eq!(
                fs::read_to_string(&tool).ok().as_deref(),
                Some("7 0 Bash\n")
            );
            heartbeat.set_state(end);
            assert!(!tool.exists(), "{end:?}");
        }
        let heartbeat = Heartbeat::new(activity, dir.path().join("gone"));
        heartbeat.touch_tools(vec![bash_started("t1")]);
        heartbeat.clear();
        assert!(!tool.exists());
    }

    #[test]
    fn heartbeat_tool_end_removes_tool_mark_and_touches() {
        let dir = tempfile::tempdir().unwrap();
        let activity = dir.path().join("activity").join("A");
        let tool = dir.path().join("tool").join("A");
        let heartbeat = Heartbeat::new(activity.clone(), dir.path().join("gone"));
        heartbeat.touch_tools(vec![bash_started("t1"), bash_started("t2")]);
        assert_eq!(
            fs::read_to_string(&tool).ok().as_deref(),
            Some("7 1 Bash\n")
        );
        heartbeat.touch_tools(vec![ToolSignal::Ended {
            id: ralph_core::stream::ToolCallId::parse("t1").unwrap(),
        }]);
        assert_eq!(
            fs::read_to_string(&tool).ok().as_deref(),
            Some("7 0 Bash\n")
        );
        heartbeat.touch_tools(vec![ToolSignal::Ended {
            id: ralph_core::stream::ToolCallId::parse("t2").unwrap(),
        }]);
        assert!(!tool.exists());
        assert!(activity.exists());
    }

    #[test]
    fn tool_mark_stays_beside_an_unfiled_activity_path() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        let heartbeat = Heartbeat::new(store.join("activity"), store.join("gone"));
        heartbeat.touch_tools(vec![bash_started("t1")]);
        assert!(store.join("activity.tool").exists());
        assert!(!dir.path().join("tool").exists());
    }
}
