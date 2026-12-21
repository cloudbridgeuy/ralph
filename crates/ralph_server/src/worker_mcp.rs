use ralph_core::changes::red::{render, Review};
use ralph_core::chat_thread_auto::is_close_report;
use ralph_core::inbox::{
    decode_message, drop_log_line, Arrival, ArrivalName, DecodeError, Entry, InboxId, Ledger, Pick,
    Selection,
};
use ralph_core::inbox_history::{self, DismissReason, Fate, Retired};
use ralph_core::inbox_tool::{dismissal, Dismissal};
use ralph_core::mcp::tool_result;
use ralph_core::worker::{
    accept_report, append_status, decode_statuses, encode_statuses, handle_request,
    inbox_file_name, refuses_repeat_report, report_event, reported_path, sent_path, status_path,
    unreported_path, waiting_path, working_path, working_status, Outcome, Report, ReportFacts,
    ReportStatus, StatusLine, WakeUp, WorkerId, REPEAT_REPORT_REFUSAL,
};
use serde_json::Value;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use tempfile::NamedTempFile;

use crate::outcome_log;
use crate::worker_changes::WorkerChanges;

const DROP_LOG: &str = "inbox-drops.jsonl";
const HISTORY_LOG: &str = "inbox-history.jsonl";
const REJECTED_DIR: &str = "rejected";
const POST_ATTEMPTS: u64 = 1000;
const WORKING_REPLY: &str =
    "Noted. You may end this turn. When the work lands, report done, blocked or question.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoadMode {
    ReadOnly,
    Repair,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LedgerState {
    Unchanged,
    Repaired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LedgerChange {
    Changed,
    Unchanged,
}

impl LedgerChange {
    fn from_changed(changed: bool) -> Self {
        if changed {
            Self::Changed
        } else {
            Self::Unchanged
        }
    }
}

struct LoadedLedger {
    ledger: Ledger,
    state: LedgerState,
}

pub struct Dropped {
    pub entries: Vec<Entry>,
    pub logged: io::Result<()>,
}

pub struct Inbox {
    dir: PathBuf,
    owner: Option<PathBuf>,
    once_per_turn: bool,
    wake_up: WakeUp,
    lock: Mutex<()>,
}

impl Inbox {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            owner: None,
            once_per_turn: false,
            wake_up: WakeUp::Never,
            lock: Mutex::new(()),
        }
    }

    pub fn requiring_owner(mut self, owner: Option<PathBuf>) -> Self {
        self.owner = owner;
        self
    }

    pub fn once_per_turn(mut self, once: bool) -> Self {
        self.once_per_turn = once;
        self
    }

    pub fn waking(mut self, wake_up: WakeUp) -> Self {
        self.wake_up = wake_up;
        self
    }

    fn accepts_report(&self) -> bool {
        accept_report(
            self.owner.is_some(),
            self.owner.as_ref().is_some_and(|owner| owner.exists()),
        )
    }

    pub fn post(&self, report: &Report, seq: u64) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let mut file = NamedTempFile::new_in(&self.dir)?;
        file.write_all(&serde_json::to_vec(report)?)?;
        for next in seq..seq.saturating_add(POST_ATTEMPTS) {
            match file.persist_noclobber(self.dir.join(inbox_file_name(report, next))) {
                Ok(_) => return Ok(()),
                Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => file = e.file,
                Err(e) => return Err(e.error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("no free inbox file name after {POST_ATTEMPTS} tries"),
        ))
    }

    fn reported_this_turn(&self, worker: &str) -> bool {
        let store = self.dir.parent().unwrap_or(Path::new("."));
        refuses_repeat_report(self.once_per_turn, reported_path(store, worker).exists())
    }

    fn log_report(&self, report: &Report, status: ReportStatus, seq: u64) {
        let store = self.dir.parent().unwrap_or(Path::new("."));
        outcome_log::record(store, &report.from.to_string(), |key| {
            report_event(&ReportFacts {
                key,
                status,
                text_bytes: report.text.len(),
                seq,
            })
        });
    }

    fn set_status(&self, worker: &str, text: &str) -> io::Result<()> {
        let store = self.dir.parent().unwrap_or(Path::new("."));
        let path = status_path(store, worker);
        let dir = path.parent().unwrap_or(store);
        fs::create_dir_all(dir)?;
        let tmp = dir.join(format!(".{worker}.{}.tmp", std::process::id()));
        let history = fs::read_to_string(&path)
            .map(|raw| decode_statuses(&raw))
            .unwrap_or_default();
        let status = StatusLine {
            at: chrono::Utc::now().to_rfc3339(),
            text: text.to_string(),
        };
        fs::write(&tmp, encode_statuses(&append_status(history, status)))?;
        fs::rename(tmp, &path)?;
        if !self.accepts_report() {
            remove_if_present(&path)?;
        }
        Ok(())
    }

    fn mark_working(&self, worker: &str, text: &str) -> io::Result<()> {
        let store = self.dir.parent().unwrap_or(Path::new("."));
        let marker = working_path(store, worker);
        if let Some(dir) = marker.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(marker, "")?;
        self.end_unreported(worker)?;
        self.set_status(worker, &working_status(text))
    }

    fn mark_reported(&self, worker: &str) -> io::Result<()> {
        self.end_unreported(worker)?;
        let store = self.dir.parent().unwrap_or(Path::new("."));
        remove_if_present(&working_path(store, worker))
    }

    fn end_unreported(&self, worker: &str) -> io::Result<()> {
        let store = self.dir.parent().unwrap_or(Path::new("."));
        let marker = reported_path(store, worker);
        if let Some(dir) = marker.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(marker, "")?;
        remove_if_present(&sent_path(store, worker))?;
        remove_if_present(&unreported_path(store, worker))?;
        remove_if_present(&waiting_path(store, worker))
    }

    fn pending(&self) -> io::Result<Vec<(PathBuf, ArrivalName)>> {
        let mut messages = match fs::read_dir(&self.dir) {
            Ok(entries) => entries
                .filter_map(|e| e.ok())
                .filter(|e| !e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path())
                .filter(|p| is_message(p))
                .filter_map(|path| ArrivalName::from_path(&path).map(|name| (path, name)))
                .collect::<Vec<_>>(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        messages.sort_by(|(left, _), (right, _)| left.cmp(right));
        Ok(messages)
    }

    fn ledger_path(&self) -> PathBuf {
        self.dir.with_extension("json")
    }

    fn copy_rejected_ledger(&self, bytes: &[u8]) -> io::Result<PathBuf> {
        let rejected_dir = self.dir.join(REJECTED_DIR);
        fs::create_dir_all(&rejected_dir)?;
        let stamp = chrono::Utc::now().format("%Y%m%d%H%M%S%9f");
        let dest = rejected_dir.join(format!("inbox-{stamp}.json"));
        fs::write(&dest, bytes)?;
        Ok(dest)
    }

    fn load_ledger_with(
        &self,
        mode: LoadMode,
        warn: &mut impl FnMut(String),
    ) -> io::Result<LoadedLedger> {
        let path = self.ledger_path();
        match fs::read(&path) {
            Ok(bytes) => {
                let (ledger, skipped) = Ledger::decode(&bytes);
                if skipped.is_empty() {
                    return Ok(LoadedLedger {
                        ledger,
                        state: LedgerState::Unchanged,
                    });
                }
                let (note, state) = match mode {
                    LoadMode::Repair => match self.copy_rejected_ledger(&bytes) {
                        Ok(dest) => (
                            format!(" (original copied to {})", dest.display()),
                            LedgerState::Repaired,
                        ),
                        Err(err) => (
                            format!(" (could not copy original to rejected: {err})"),
                            LedgerState::Unchanged,
                        ),
                    },
                    LoadMode::ReadOnly => (String::new(), LedgerState::Unchanged),
                };
                for entry in skipped {
                    warn(format!(
                        "skipping malformed inbox ledger {}{note}: {entry}",
                        path.display()
                    ));
                }
                Ok(LoadedLedger { ledger, state })
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(LoadedLedger {
                ledger: Ledger::default(),
                state: LedgerState::Unchanged,
            }),
            Err(e) => Err(e),
        }
    }

    fn load_ledger(&self) -> io::Result<Ledger> {
        Ok(self
            .load_ledger_with(LoadMode::ReadOnly, &mut |message| {
                crate::warn::warn(message)
            })?
            .ledger)
    }

    fn save_ledger(&self, ledger: &Ledger) -> io::Result<()> {
        let path = self.ledger_path();
        let tmp = path.with_file_name(".inbox.json.tmp");
        fs::write(&tmp, serde_json::to_vec(ledger)?)?;
        fs::rename(tmp, path)
    }

    fn reject_message(&self, path: &Path) -> io::Result<PathBuf> {
        let rejected_dir = self.dir.join(REJECTED_DIR);
        fs::create_dir_all(&rejected_dir)?;
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing file name"))?;
        let dest = rejected_dir.join(name);
        fs::rename(path, &dest)?;
        Ok(dest)
    }

    fn reject_and_warn(&self, path: &Path, reason: &DecodeError, warn: &mut impl FnMut(String)) {
        match self.reject_message(path) {
            Ok(dest) => warn(format!(
                "moved malformed inbox file {} to {}: {reason}",
                path.display(),
                dest.display()
            )),
            Err(move_err) => warn(format!(
                "skipping malformed inbox file {} (could not move to rejected: {move_err}): {reason}",
                path.display()
            )),
        }
    }

    fn sync_with<T>(
        &self,
        warn: &mut impl FnMut(String),
        act: impl FnOnce(&mut Ledger) -> (T, LedgerChange),
    ) -> io::Result<T> {
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let LoadedLedger { mut ledger, state } = self.load_ledger_with(LoadMode::Repair, warn)?;
        let pending = self.pending()?;
        let mut arrivals = Vec::new();
        let mut accepted = Vec::new();
        for (path, name) in pending {
            let bytes = match fs::read(&path) {
                Ok(bytes) => bytes,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            match decode_message(&bytes) {
                Ok(report) => {
                    arrivals.push(Arrival { name, report });
                    accepted.push(path);
                }
                Err(reason) => self.reject_and_warn(&path, &reason, warn),
            }
        }
        let ingested = !accepted.is_empty();
        ledger.ingest(arrivals);
        let (value, change) = act(&mut ledger);
        let should_save = match (state, change) {
            (LedgerState::Repaired, LedgerChange::Changed | LedgerChange::Unchanged)
            | (LedgerState::Unchanged, LedgerChange::Changed) => true,
            (LedgerState::Unchanged, LedgerChange::Unchanged) => ingested,
        };
        if should_save {
            self.save_ledger(&ledger)?;
        }
        for path in accepted {
            remove_if_present(&path)?;
        }
        Ok(value)
    }

    fn sync<T>(&self, act: impl FnOnce(&mut Ledger) -> (T, LedgerChange)) -> io::Result<T> {
        self.sync_with(&mut |message| crate::warn::warn(message), act)
    }

    pub fn peek(&self) -> io::Result<Vec<Report>> {
        self.sync(|ledger| (ledger.reports(), LedgerChange::Unchanged))
    }

    pub fn unread_count(&self) -> io::Result<usize> {
        Ok(self.load_ledger()?.reports().len() + self.pending()?.len())
    }

    fn history_path(&self) -> PathBuf {
        self.dir.with_file_name(HISTORY_LOG)
    }

    fn retire(&self, entries: &[Entry], fate: &Fate) {
        let left_at = chrono::Utc::now();
        let written = entries
            .iter()
            .filter(|entry| !is_close_report(&entry.report))
            .map(|entry| {
                serde_json::to_string(&Retired {
                    id: entry.id,
                    fate: fate.clone(),
                    left_at,
                    report: entry.report.clone(),
                })
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(io::Error::from)
            .and_then(|lines| match lines.as_slice() {
                [] => Ok(()),
                lines => append_line(&self.history_path(), &lines.join("\n")),
            });
        if let Err(error) = written {
            crate::warn::warn(format!("could not write the inbox history: {error}"));
        }
    }

    fn read_history(&self) -> io::Result<Vec<Retired>> {
        let path = self.history_path();
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let (rows, skipped) = inbox_history::decode(&bytes);
        for entry in skipped {
            crate::warn::warn(format!(
                "skipping malformed inbox history {}: {entry}",
                path.display()
            ));
        }
        Ok(rows)
    }

    pub fn drain(&self, selection: Selection, fate: Fate) -> io::Result<Vec<Report>> {
        self.sync(|ledger| {
            let entries = ledger.take(selection);
            self.retire(&entries, &fate);
            let reports: Vec<Report> = entries.into_iter().map(|entry| entry.report).collect();
            let change = LedgerChange::from_changed(!reports.is_empty());
            (reports, change)
        })
    }

    pub fn dismiss(&self, id: InboxId, reason: &DismissReason) -> io::Result<Dismissal> {
        self.sync(|ledger| match dismissal(ledger.entries(), id) {
            Dismissal::Dismissed(entry) => {
                ledger.remove(entry.id);
                self.retire(
                    std::slice::from_ref(&entry),
                    &Fate::Dismissed(reason.clone()),
                );
                (Dismissal::Dismissed(entry), LedgerChange::Changed)
            }
            refused => (refused, LedgerChange::Unchanged),
        })
    }

    pub fn drain_closes(&self) -> io::Result<Vec<Report>> {
        self.sync(|ledger| {
            let reports = ledger.take_closes();
            let change = LedgerChange::from_changed(!reports.is_empty());
            (reports, change)
        })
    }

    pub fn drop_report(&self, pick: Pick) -> io::Result<Option<Entry>> {
        let log = self.dir.with_file_name(DROP_LOG);
        self.sync(|ledger| match ledger.find(pick).cloned() {
            None => (Ok(None), LedgerChange::Unchanged),
            Some(entry) => match append_line(&log, &drop_log_line(&entry, chrono::Utc::now())) {
                Err(e) => (Err(e), LedgerChange::Unchanged),
                Ok(()) => {
                    self.retire(std::slice::from_ref(&entry), &Fate::Dropped);
                    ledger.remove(entry.id);
                    (Ok(Some(entry)), LedgerChange::Changed)
                }
            },
        })?
    }

    pub fn drop_worker(&self, worker: &WorkerId) -> io::Result<Dropped> {
        let log = self.dir.with_file_name(DROP_LOG);
        self.sync(|ledger| {
            let entries = ledger.drop_worker(worker.as_str());
            self.retire(&entries, &Fate::Dropped);
            let now = chrono::Utc::now();
            let logged = entries
                .iter()
                .try_for_each(|entry| append_line(&log, &drop_log_line(entry, now)));
            let change = LedgerChange::from_changed(!entries.is_empty());
            (Dropped { entries, logged }, change)
        })
    }

    pub fn with_history(&self) -> io::Result<(Ledger, Vec<Retired>)> {
        self.sync(|ledger| {
            let joined = self.read_history().map(|history| (ledger.clone(), history));
            (joined, LedgerChange::Unchanged)
        })?
    }

    pub fn ledger(&self) -> io::Result<Ledger> {
        self.sync(|ledger| (ledger.clone(), LedgerChange::Unchanged))
    }
}

fn append_line(path: &Path, line: &str) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(file, "{line}")?;
    file.sync_all()
}

fn is_message(path: &Path) -> bool {
    path.parent()
        .and_then(|parent| parent.file_name())
        .is_none_or(|name| name != REJECTED_DIR)
        && path.extension().is_some_and(|ext| ext == "json")
        && path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| !n.starts_with('.'))
}

pub fn run_stdio_server(
    worker: &str,
    inbox: &Inbox,
    changes: Option<&WorkerChanges>,
    input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    let worker_id = WorkerId::parse(worker).map_err(io::Error::other)?;
    let mut seq = 0;
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let request: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                crate::warn::warn(format!("ignoring malformed JSON-RPC line: {e}"));
                continue;
            }
        };
        let response = match handle_request(&request, inbox.wake_up) {
            Outcome::Silent => continue,
            Outcome::Respond(v) => v,
            Outcome::Status { id, text, signal } => {
                if !inbox.accepts_report() {
                    tool_result(id, "Could not set status: worker closed.", true)
                } else {
                    match inbox.set_status(worker, &text) {
                        Ok(()) => match signal {
                            ralph_core::worker::StatusSignal::Progress => {
                                tool_result(id, "Status set.", false)
                            }
                            ralph_core::worker::StatusSignal::AssertionFailed => {
                                let red = changes
                                    .ok_or_else(|| io::Error::other("snapshots unavailable"))
                                    .and_then(WorkerChanges::snapshot_red);
                                match red {
                                    Ok(number) => tool_result(
                                        id,
                                        &format!(
                                            "Status set; worker declared red {} saved.",
                                            number.0
                                        ),
                                        false,
                                    ),
                                    Err(e) => tool_result(
                                        id,
                                        &format!("Could not save red snapshot: {e}"),
                                        true,
                                    ),
                                }
                            }
                        },
                        Err(e) => tool_result(id, &format!("Could not set status: {e}"), true),
                    }
                }
            }
            Outcome::Working { id, text } => {
                if !inbox.accepts_report() {
                    tool_result(id, "Could not deliver: worker closed.", true)
                } else {
                    match inbox.mark_working(worker, &text) {
                        Ok(()) => tool_result(id, WORKING_REPLY, false),
                        Err(e) => tool_result(id, &format!("Could not record working: {e}"), true),
                    }
                }
            }
            Outcome::Report { id, status, text } => {
                if !inbox.accepts_report() {
                    let closed = tool_result(id, "Could not deliver: worker closed.", true);
                    writeln!(output, "{closed}")?;
                    output.flush()?;
                    continue;
                }
                if inbox.reported_this_turn(worker) {
                    let refused = tool_result(id, REPEAT_REPORT_REFUSAL, true);
                    writeln!(output, "{refused}")?;
                    output.flush()?;
                    continue;
                }
                seq += 1;
                let report = Report::from_worker(
                    &worker_id,
                    chrono::Utc::now(),
                    status,
                    changes.map_or_else(
                        || {
                            if status == ReportStatus::Done {
                                format!("{text}\n\n{}", render(&[Review::Unavailable]).join("\n"))
                            } else {
                                text.clone()
                            }
                        },
                        |changes| changes.attach_to(&text, status),
                    ),
                );
                match inbox.post(&report, seq) {
                    Ok(()) => {
                        inbox.log_report(&report, status, seq);
                        if let Err(e) = inbox.mark_reported(worker) {
                            crate::warn::warn(format!("could not write the reported marker: {e}"));
                        }
                        tool_result(
                            id,
                            "Delivered. Stop and wait for the person's answer.",
                            false,
                        )
                    }
                    Err(e) => tool_result(id, &format!("Could not deliver: {e}"), true),
                }
            }
        };
        writeln!(output, "{response}")?;
        output.flush()?;
    }
    Ok(())
}

pub(crate) fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "worker_mcp_tests.rs"]
mod inbox_tests;
