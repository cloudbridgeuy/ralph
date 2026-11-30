use crate::chat_status::{actionable_ids, Status, WorkerState};
use crate::chat_thread_auto::is_close_report;
use crate::inbox::{Entry, Position};
use crate::schedule::watch_id;
use crate::schedule_worker::{source_matches_worker, worker_id};
use crate::worker::{Sender, WorkerId};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ops::Range;

const HOLD: &str = "/hold";
const CTRL_Q: u8 = 0x11;
const CTRL_D: u8 = 0x04;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HoldFilter {
    Any,
    Source(String),
    Set(Vec<String>),
}

impl HoldFilter {
    pub fn parse(args: &str) -> Option<Self> {
        let mut sources: Vec<String> = Vec::new();
        for token in args.split_whitespace() {
            if !sources.iter().any(|source| source == token) {
                sources.push(token.to_string());
            }
        }
        match sources.len() {
            0 => Some(HoldFilter::Any),
            1 => sources.pop().map(HoldFilter::Source),
            _ => Some(HoldFilter::Set(sources)),
        }
    }

    pub fn label(&self) -> Cow<'_, str> {
        match self {
            HoldFilter::Any => Cow::Borrowed("anyone"),
            HoldFilter::Source(source) => Cow::Borrowed(source),
            HoldFilter::Set(sources) => Cow::Owned(sources.join(", ")),
        }
    }

    pub fn bar_variants(&self) -> Vec<String> {
        let label = self.label();
        match self {
            HoldFilter::Set(sources) => {
                vec![format!("from {label}"), format!("from {}", sources.len())]
            }
            _ => vec![format!("from {label}"), label.to_string()],
        }
    }

    pub fn render(&self) -> String {
        match self {
            HoldFilter::Any => HOLD.to_string(),
            HoldFilter::Source(source) => format!("{HOLD} {source}"),
            HoldFilter::Set(sources) => format!("{HOLD} {}", sources.join(" ")),
        }
    }

    pub fn matches(&self, entry: &Entry) -> bool {
        match self {
            HoldFilter::Any => true,
            HoldFilter::Source(source) => sent_by(source, &entry.report.from),
            HoldFilter::Set(sources) => sources
                .iter()
                .any(|source| sent_by(source, &entry.report.from)),
        }
    }
}

fn sent_by(source: &str, from: &Sender) -> bool {
    from.addresses()
        .iter()
        .any(|address| source_matches_worker(source, address))
}

pub fn first_match(entries: &[Entry], filter: &HoldFilter) -> Option<Position> {
    entries
        .iter()
        .position(|entry| !is_close_report(&entry.report) && filter.matches(entry))
        .and_then(Position::at_index)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldCheck {
    Wait,
    Item(Position),
    Ended,
}

pub fn hold_check(
    filter: &HoldFilter,
    pending: &[Entry],
    status: &Status,
    posted: &BTreeSet<WorkerId>,
) -> HoldCheck {
    match first_match(pending, filter) {
        Some(position) => HoldCheck::Item(position),
        None if sources_exited(filter, status, posted) => HoldCheck::Ended,
        None => HoldCheck::Wait,
    }
}

fn sources_exited(filter: &HoldFilter, status: &Status, posted: &BTreeSet<WorkerId>) -> bool {
    let sources = match filter {
        HoldFilter::Any => return false,
        HoldFilter::Source(source) => std::slice::from_ref(source),
        HoldFilter::Set(sources) => sources,
    };
    sources.iter().all(|source| {
        let mut listed = status
            .workers
            .iter()
            .filter(|worker| worker.id == *source)
            .peekable();
        listed.peek().is_some()
            && listed.all(WorkerState::is_gone)
            && posted.iter().any(|id| id.as_str() == source)
            && !may_still_report(source, status)
    })
}

fn may_still_report(source: &str, status: &Status) -> bool {
    status.watches.iter().any(|watch| watch.id == source)
        || status
            .schedule
            .iter()
            .any(|task| source_matches_worker(source, &worker_id(&task.id)))
}

pub fn redraw(bar: &str, painted: usize, columns: usize) -> String {
    let up = match painted.div_ceil(columns.max(1)).saturating_sub(1) {
        0 => String::new(),
        rows => format!("\x1b[{rows}A"),
    };
    format!("\r{up}\x1b[J{}", bar.trim_end_matches('\n'))
}

pub fn hold_targets(status: &Status) -> BTreeSet<String> {
    let workers = status
        .workers
        .iter()
        .map(|worker| worker.id.clone())
        .filter(|id| WorkerId::parse(id).is_ok());
    targets(workers, status)
}

pub(crate) fn offered_hold_targets(status: &Status) -> BTreeSet<String> {
    targets(actionable_ids(&status.workers), status)
}

fn targets(workers: impl IntoIterator<Item = String>, status: &Status) -> BTreeSet<String> {
    workers
        .into_iter()
        .chain(status.watches.iter().map(|watch| watch.id.clone()))
        .chain(status.schedule.iter().map(|task| watch_id(&task.id)))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoldCompletion {
    pub span: Range<usize>,
    pub values: Vec<String>,
}

pub fn hold_completions(line: &str, cursor: usize, status: &Status) -> Option<HoldCompletion> {
    let args = command_args(line, cursor, HOLD)?;
    Some(word_completion(args, cursor, offered_hold_targets(status)))
}

pub(crate) fn command_args<'a>(line: &'a str, cursor: usize, command: &str) -> Option<&'a str> {
    let args = line.get(..cursor)?.trim_start().strip_prefix(command)?;
    args.starts_with(char::is_whitespace).then_some(args)
}

pub(crate) fn word_completion(
    args: &str,
    cursor: usize,
    targets: BTreeSet<String>,
) -> HoldCompletion {
    let partial = args.rsplit(char::is_whitespace).next().unwrap_or_default();
    let typed: BTreeSet<&str> = args[..args.len() - partial.len()]
        .split_whitespace()
        .collect();
    let candidates: BTreeSet<String> = targets
        .into_iter()
        .filter(|candidate| candidate.starts_with(partial) && !typed.contains(candidate.as_str()))
        .collect();
    HoldCompletion {
        span: cursor - partial.len()..cursor,
        values: candidates.into_iter().collect(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Leave;

pub fn hold_key(bytes: &[u8]) -> Option<Leave> {
    bytes
        .iter()
        .any(|byte| matches!(*byte, CTRL_Q | CTRL_D))
        .then_some(Leave)
}

#[cfg(test)]
mod tests;
