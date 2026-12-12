use crate::process_tree::group_table;
use crate::subprocess::{native_parent, native_start};
use crate::tool_path::tool_command;
use crate::transport::stdio::stop_group;
use crate::warn::warn;
use ralph_core::chat_memory::instance_id;
use ralph_core::worker::{
    agent_held, caller_owns_worker, cursor_group_reclaimable, group_live, interrupt_result_text,
    owned_by, sweep_decision, HandoffFiles, HarnessId, InterruptOutcome, OwnerFacts, OwnerRecord,
    SessionRef, SessionRegistry, Sweep, Worker, WorkerId, AGY_OWNER_DIR, CLAUDE_OWNER_DIR,
    CLAUDE_SESSION_DIR, CODEX_OWNER_DIR, CODEX_SESSION_DIR, CURSOR_OWNER_DIR, CURSOR_SESSION_DIR,
    OPENCODE_SESSION_DIR,
};
use std::cell::LazyCell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{self, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(crate) const TERM_GRACE: Duration = Duration::from_secs(3);
pub(crate) const TERM_POLL: Duration = Duration::from_millis(20);

pub(crate) fn signal_group(group: u32, signal: &str) {
    Command::new("kill")
        .args([format!("-{signal}"), "--".to_string(), format!("-{group}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok();
}

pub fn process_start(pid: u32) -> Option<String> {
    let output = tool_command("ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    let start = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!start.is_empty()).then_some(start)
}

pub fn own_instance() -> Option<&'static str> {
    static OWN: OnceLock<Option<String>> = OnceLock::new();
    OWN.get_or_init(|| {
        let pid = process::id();
        process_start(pid).map(|start| instance_id(pid, &start))
    })
    .as_deref()
}

static SESSIONS: LazyLock<Mutex<SessionRegistry>> = LazyLock::new(Mutex::default);

fn sessions() -> MutexGuard<'static, SessionRegistry> {
    SESSIONS.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) struct SessionOwner(Option<(PathBuf, String)>);

impl SessionOwner {
    pub(crate) fn open(store_dir: &Path) -> Self {
        Self(
            store_dir
                .canonicalize()
                .ok()
                .zip(own_instance())
                .map(|(store, process)| {
                    let instance = sessions().register(process, store.clone());
                    (store, instance)
                }),
        )
    }
}

impl Drop for SessionOwner {
    fn drop(&mut self) {
        if let Some((store, instance)) = &self.0 {
            sessions().unregister(store, instance);
        }
    }
}

fn owner_instance(owner: &Path) -> Option<String> {
    let store = owner
        .parent()
        .and_then(Path::parent)
        .and_then(|store| store.canonicalize().ok());
    match store {
        Some(store) => sessions()
            .owner_instance(&store, own_instance())
            .map(str::to_string),
        None => own_instance().map(str::to_string),
    }
}

pub(crate) fn mine(owner: &Path, record: &OwnerRecord) -> bool {
    owned_by(record, process::id(), owner_instance(owner).as_deref())
}

fn holder_alive(record: &OwnerRecord) -> bool {
    alive_since(record.chat_pid, &record.chat_start) && !sessions().closed_holder(record)
}

fn alive_since(pid: u32, start: &str) -> bool {
    process_start(pid).is_some_and(|current| current == start)
}

fn ancestry_with(start: u32, parent_of: impl Fn(u32) -> Option<u32>) -> Vec<u32> {
    let mut pids = vec![start];
    while let Some(parent) = pids.last().and_then(|pid| parent_of(*pid)) {
        if parent <= 1 || pids.contains(&parent) {
            break;
        }
        pids.push(parent);
    }
    pids
}

fn own_ancestry() -> Vec<u32> {
    ancestry_with(process::id(), parent_pid)
}

fn parent_pid(pid: u32) -> Option<u32> {
    native_parent(pid).or_else(|| ps_parent(pid))
}

fn ps_parent(pid: u32) -> Option<u32> {
    let output = tool_command("ps")
        .args(["-o", "ppid=", "-p", &pid.to_string()])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

pub fn report_start_warning(warning: String, spawn_file: Option<&Path>) {
    match spawn_file {
        Some(path) if write_file(path, &warning).is_ok() => {}
        _ => warn(warning),
    }
}

fn owned_by_ancestry(files: &HandoffFiles, ancestry: &[u32]) -> bool {
    fs::read_to_string(&files.owner)
        .ok()
        .and_then(|text| OwnerRecord::parse(&text))
        .is_some_and(|record| caller_owns_worker(record.chat_pid, ancestry))
}

pub fn caller_owns(files: &HandoffFiles) -> bool {
    owned_by_ancestry(files, &own_ancestry())
}

fn owned_ids(store_dir: &Path, dir: &str, files: fn(&Path, &str) -> HandoffFiles) -> Vec<String> {
    let ancestry = LazyCell::new(own_ancestry);
    let mut ids: Vec<String> = request_ids(store_dir, dir)
        .into_iter()
        .filter(|id| owned_by_ancestry(&files(store_dir, id), &ancestry))
        .collect();
    ids.sort();
    ids
}

pub fn owned_agy_ids(store_dir: &Path) -> Vec<String> {
    owned_ids(store_dir, AGY_OWNER_DIR, HandoffFiles::agy)
}

pub fn owned_cursor_ids(store_dir: &Path) -> Vec<String> {
    owned_ids(store_dir, CURSOR_OWNER_DIR, HandoffFiles::cursor)
}

pub fn owned_claude_ids(store_dir: &Path) -> Vec<String> {
    owned_ids(store_dir, CLAUDE_OWNER_DIR, HandoffFiles::claude)
}

pub fn owned_codex_ids(store_dir: &Path) -> Vec<String> {
    owned_ids(store_dir, CODEX_OWNER_DIR, HandoffFiles::codex)
}

pub fn acp_alive_ids(store_dir: &Path) -> Vec<String> {
    let mut ids: Vec<String> = request_ids(store_dir, CURSOR_OWNER_DIR)
        .into_iter()
        .filter(|id| {
            owner_facts(&HandoffFiles::cursor(store_dir, id).owner)
                .is_some_and(|(_, facts)| agent_held(facts))
        })
        .collect();
    ids.sort();
    ids
}

const SESSION_DIRS: [(HarnessId, &str); 5] = [
    (HarnessId::Cursor, CURSOR_SESSION_DIR),
    (HarnessId::Codex, CODEX_SESSION_DIR),
    (HarnessId::Claude, CLAUDE_SESSION_DIR),
    (HarnessId::Agy, "agy-session"),
    (HarnessId::Opencode, OPENCODE_SESSION_DIR),
];

pub fn resumable_ids(store_dir: &Path) -> Vec<String> {
    let mut ids: Vec<String> = SESSION_DIRS
        .iter()
        .flat_map(|(_, dir)| request_ids(store_dir, dir))
        .collect();
    ids.sort();
    ids
}

pub fn saved_workers(store_dir: &Path) -> Vec<Worker> {
    SESSION_DIRS
        .iter()
        .flat_map(|(harness, dir)| {
            request_ids(store_dir, dir)
                .into_iter()
                .filter_map(move |name| {
                    let session = SessionRef::new(store_dir.join(dir).join(&name));
                    Worker::saved(WorkerId::parse(&name).ok()?, *harness, session).ok()
                })
        })
        .collect()
}

pub(crate) fn owner_facts(owner: &Path) -> Option<(Option<OwnerRecord>, OwnerFacts)> {
    let text = fs::read_to_string(owner).ok()?;
    let record = OwnerRecord::parse(&text);
    let chat_alive = record.as_ref().is_some_and(holder_alive);
    let facts = OwnerFacts {
        chat_alive,
        group_alive: record
            .as_ref()
            .is_some_and(|record| group_alive(record, owner)),
        mine: chat_alive && record.as_ref().is_some_and(|record| mine(owner, record)),
    };
    Some((record, facts))
}

fn group_alive(record: &OwnerRecord, owner: &Path) -> bool {
    let leader = process_start(record.group);
    let reclaimable = leader.is_none()
        && owner
            .parent()
            .and_then(Path::file_name)
            .is_none_or(|name| name != AGY_OWNER_DIR)
        && cursor_group_reclaimable(&group_table(), record.group);
    group_live(leader.as_deref(), &record.group_start, reclaimable)
}

pub fn sweep_owner(files: &HandoffFiles) -> Option<Sweep> {
    let (record, facts) = owner_facts(&files.owner)?;
    let decision = sweep_decision(facts);
    if let (Sweep::Reclaim { kill_group: true }, Some(record)) = (decision, &record) {
        stop_group(record.group, || {
            alive_since(record.group, &record.group_start)
        });
    }
    if matches!(decision, Sweep::Reclaim { .. }) {
        for path in files.all() {
            fs::remove_file(path).ok();
        }
        fs::remove_dir_all(&files.prompt).ok();
        fs::remove_dir_all(&files.interrupt).ok();
        fs::remove_dir_all(&files.interrupt_result).ok();
    }
    Some(decision)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProcessIdentity {
    Matches,
    GoneOrReused,
    Unknown,
}

fn identity_from(start: Option<&str>, expected: &str, error: Option<i32>) -> ProcessIdentity {
    match start {
        Some(actual) if actual == expected => ProcessIdentity::Matches,
        Some(_) => ProcessIdentity::GoneOrReused,
        None if error == Some(libc::ESRCH) => ProcessIdentity::GoneOrReused,
        None => ProcessIdentity::Unknown,
    }
}

pub(crate) fn agy_identity(pid: u32, expected: &str) -> ProcessIdentity {
    let start = process_start(pid);
    let error = if start.is_none() {
        match libc::pid_t::try_from(pid) {
            Ok(pid) if pid > 0 => {
                let result = unsafe { libc::kill(pid, 0) };
                if result == -1 {
                    io::Error::last_os_error().raw_os_error()
                } else {
                    None
                }
            }
            _ => None,
        }
    } else {
        None
    };
    identity_from(start.as_deref(), expected, error)
}

pub(crate) fn reclaim_agy(owner: &Path) -> bool {
    let Some(record) = fs::read_to_string(owner)
        .ok()
        .and_then(|text| OwnerRecord::parse(&text))
    else {
        return owner
            .symlink_metadata()
            .is_err_and(|error| error.kind() == io::ErrorKind::NotFound);
    };
    if agy_identity(record.chat_pid, &record.chat_start) != ProcessIdentity::GoneOrReused
        && !sessions().closed_holder(&record)
    {
        return false;
    }
    match agy_identity(record.group, &record.group_start) {
        ProcessIdentity::Matches => {
            stop_group(record.group, || {
                agy_identity(record.group, &record.group_start) == ProcessIdentity::Matches
            });
            if agy_identity(record.group, &record.group_start) != ProcessIdentity::GoneOrReused {
                return false;
            }
        }
        ProcessIdentity::Unknown => return false,
        ProcessIdentity::GoneOrReused => {}
    }
    reclaim_agy_decision(owner, Sweep::Reclaim { kill_group: false })
}

pub(crate) fn reclaim_agy_decision(owner: &Path, decision: Sweep) -> bool {
    matches!(decision, Sweep::Reclaim { .. }) && fs::remove_file(owner).is_ok()
}

pub fn write_owner_record(owner: &Path, group: u32, agent: &str) -> Result<(), String> {
    let chat = process::id();
    let chat_start = process_start(chat).ok_or("could not read the chat start time")?;
    let record = OwnerRecord {
        chat_pid: chat,
        instance: Some(owner_instance(owner).unwrap_or_else(|| instance_id(chat, &chat_start))),
        chat_start,
        group,
        group_start: process_start(group)
            .ok_or_else(|| format!("could not read the {agent} agent start time"))?,
        agent_start: native_start(group),
    };
    write_file(owner, &record.render())
        .map_err(|e| format!("could not write the {agent} owner file: {e}"))
}

pub fn claim_owner(owner: &Path) -> io::Result<()> {
    let chat = process::id();
    let start = process_start(chat)
        .ok_or_else(|| io::Error::other("could not read the chat start time"))?;
    let record = OwnerRecord {
        chat_pid: chat,
        chat_start: start.clone(),
        group: chat,
        instance: Some(owner_instance(owner).unwrap_or_else(|| instance_id(chat, &start))),
        group_start: start,
        agent_start: None,
    };
    let name = owner.file_name().unwrap_or_default().to_string_lossy();
    let pending = owner
        .parent()
        .and_then(Path::parent)
        .unwrap_or(owner)
        .join(format!(".claim-{name}-{chat}"));
    write_file(&pending, &record.render())?;
    if let Some(dir) = owner.parent() {
        fs::create_dir_all(dir)?;
    }
    let linked = fs::hard_link(&pending, owner);
    fs::remove_file(&pending).ok();
    linked
}

pub fn write_file(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, text)
}

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn atomic_temp_name(file: &str, pid: u32, seq: u64) -> String {
    format!(".{file}.{pid}.{seq}.tmp")
}

pub fn write_file_atomic(path: &Path, text: &str) -> io::Result<()> {
    let file = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::other("marker path has no file name"))?;
    let temp = path.with_file_name(atomic_temp_name(
        file,
        process::id(),
        TEMP_SEQ.fetch_add(1, Ordering::Relaxed),
    ));
    write_file(&temp, text)
        .and_then(|()| fs::rename(&temp, path))
        .inspect_err(|_| {
            fs::remove_file(&temp).ok();
        })
}

pub fn write_interrupt_result(results: &Path, entry: &str, outcome: InterruptOutcome) {
    let pending = results.join(format!(".{entry}"));
    if write_file(&pending, interrupt_result_text(outcome)).is_ok() {
        fs::rename(&pending, results.join(entry)).ok();
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

pub(crate) fn request_ids(store_dir: &Path, dir: &str) -> Vec<String> {
    fs::read_dir(store_dir.join(dir))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn worker_ids(store_dir: &Path, dir: &str) -> Vec<WorkerId> {
    request_ids(store_dir, dir)
        .into_iter()
        .filter_map(|id| {
            WorkerId::parse(&id)
                .inspect_err(|error| warn(format!("skipping worker {id}: {error}")))
                .ok()
        })
        .collect()
}

pub(crate) fn take_answer(files: &HandoffFiles, handle: impl FnOnce(&str) -> Result<(), String>) {
    if fs::rename(&files.answer, &files.claim).is_err() {
        return;
    }
    let outcome = match fs::read_to_string(&files.claim) {
        Ok(text) => handle(&text),
        Err(error) => Err(format!("could not read the permission answer: {error}")),
    };
    if let Err(message) = outcome {
        write_file(&files.error, &message).ok();
    }
    fs::remove_file(&files.claim).ok();
}

pub(crate) fn queued_entries(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map(|dir| {
            dir.filter_map(Result::ok)
                .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
                .map(|entry| entry.path())
                .collect()
        })
        .unwrap_or_default();
    entries.sort();
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ancestry_stops_at_init_and_at_cycles() {
        let parents = |pid: u32| match pid {
            30 => Some(20),
            20 => Some(10),
            10 => Some(1),
            _ => None,
        };
        assert_eq!(ancestry_with(30, parents), vec![30, 20, 10]);
        assert_eq!(ancestry_with(5, |_| Some(5)), vec![5]);
    }

    #[test]
    fn own_parent_is_read_without_spawning_ps() {
        let expected = u32::try_from(unsafe { libc::getppid() }).ok();
        assert_eq!(native_parent(process::id()), expected);
    }

    #[test]
    fn unreadable_live_process_is_not_reclaimed() {
        assert_eq!(
            identity_from(None, "old", Some(libc::EPERM)),
            ProcessIdentity::Unknown
        );
        assert_eq!(identity_from(None, "old", None), ProcessIdentity::Unknown);
        assert_eq!(
            identity_from(None, "old", Some(libc::ESRCH)),
            ProcessIdentity::GoneOrReused
        );
        assert_eq!(
            identity_from(Some("new"), "old", None),
            ProcessIdentity::GoneOrReused
        );
        assert_eq!(
            identity_from(Some("old"), "old", None),
            ProcessIdentity::Matches
        );
    }

    #[test]
    fn an_atomic_write_replaces_the_text_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("blocked").join("A");
        write_file_atomic(&marker, "old").unwrap();
        write_file_atomic(&marker, "new").unwrap();
        assert_eq!(fs::read_to_string(&marker).unwrap(), "new");
        let left: Vec<_> = fs::read_dir(marker.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, ["A"]);
    }

    #[test]
    fn atomic_temp_names_stay_beside_the_target_per_process() {
        assert_eq!(atomic_temp_name("A", 7, 1), ".A.7.1.tmp");
        assert_ne!(atomic_temp_name("A", 7, 1), atomic_temp_name("A", 8, 1));
        assert_ne!(atomic_temp_name("A", 7, 1), atomic_temp_name("A", 7, 2));
    }

    #[test]
    fn a_failed_atomic_write_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("A");
        fs::create_dir_all(target.join("child")).unwrap();
        assert!(write_file_atomic(&target, "x").is_err());
        let left: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, ["A"]);
    }

    #[test]
    fn claim_owner_succeeds_once_and_leaves_a_parseable_record() {
        let store = tempfile::tempdir().unwrap();
        let owner = store.path().join("codex").join("A");
        claim_owner(&owner).unwrap();
        let second = claim_owner(&owner).unwrap_err();
        assert_eq!(second.kind(), io::ErrorKind::AlreadyExists);
        let record = OwnerRecord::parse(&fs::read_to_string(&owner).unwrap()).unwrap();
        assert_eq!(record.chat_pid, process::id());
        assert_eq!(fs::read_dir(store.path()).unwrap().count(), 1);
    }

    #[test]
    fn taking_an_answer_claims_it_runs_the_handler_and_reports_its_error() {
        let dir = tempfile::tempdir().unwrap();
        let files = HandoffFiles::codex(dir.path(), "A");
        let mut calls = 0;
        take_answer(&files, |_| {
            calls += 1;
            Ok(())
        });
        assert_eq!(calls, 0);
        write_file(&files.answer, "body").unwrap();
        let mut seen = None;
        take_answer(&files, |text| {
            seen = Some((
                text.to_string(),
                files.answer.exists(),
                files.claim.exists(),
            ));
            Err("stale request".to_string())
        });
        assert_eq!(seen, Some(("body".to_string(), false, true)));
        assert_eq!(fs::read_to_string(&files.error).unwrap(), "stale request");
        assert!(!files.answer.exists() && !files.claim.exists());
    }

    #[test]
    fn an_unreadable_claim_writes_an_error_instead_of_reporting_success() {
        let dir = tempfile::tempdir().unwrap();
        let files = HandoffFiles::opencode(dir.path(), "A");
        fs::create_dir_all(&files.answer).unwrap();
        let mut called = false;
        take_answer(&files, |_| {
            called = true;
            Ok(())
        });
        assert!(!called);
        let error = fs::read_to_string(&files.error).unwrap_or_default();
        assert!(
            error.starts_with("could not read the permission answer: "),
            "error file was {error:?}"
        );
        assert!(!files.answer.exists());
    }

    #[test]
    fn resumable_ids_include_every_harness_session_record() {
        let store = tempfile::tempdir().unwrap();
        for (dir, id) in [
            (CURSOR_SESSION_DIR, "C-1"),
            (CODEX_SESSION_DIR, "X-1"),
            (CLAUDE_SESSION_DIR, "H-1"),
            ("agy-session", "A-1"),
            (OPENCODE_SESSION_DIR, "O-1"),
        ] {
            fs::create_dir_all(store.path().join(dir)).unwrap();
            fs::write(store.path().join(dir).join(id), "{}").unwrap();
        }
        assert_eq!(
            resumable_ids(store.path()),
            ["A-1", "C-1", "H-1", "O-1", "X-1"]
        );
    }
}
