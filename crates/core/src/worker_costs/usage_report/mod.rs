pub mod cache_periods;
pub mod cache_saving;
pub mod cache_text;
pub mod cache_view;
pub mod chart;
pub mod compare;
pub mod model_view;
pub mod text;

use super::tickets::{window_position, WorkerWindow};
use super::window::instant;
use super::{builtin_prices, computed_usd, Source, Tokens, Usd, UNKNOWN};
use crate::chat_backend::MemoryHarness;
use crate::chat_process::{normalize_costs, UsageLine};
use crate::chat_send_it::SendItRunId;
use crate::chat_thread_id::ThreadId;
use crate::wire::price::{strip_openai_prefix, PriceTable};
use crate::wire::view::Pricing;
use crate::worker::{resolve_ticket, HarnessId, TicketKeys};
use chrono::{DateTime, Datelike, NaiveDate, NaiveTime, TimeZone, Utc};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

pub const MODEL_MISSING: &str = "(model missing)";
pub const EST: &str = "est.";
pub const EXCLUDED: &str = "excluded";
pub const NO_DATA: &str = "no data";
pub const NO_PRICE: &str = "no price";
const TOTAL: &str = "total";

type SortKey = (u8, String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Main,
    Nap,
    Merge,
    Ask,
    Subagent,
    Worker,
    Verify,
}

impl Role {
    pub fn of(kind: &str) -> Option<Role> {
        match kind {
            "turn" | "ping" => Some(Role::Main),
            "nap" | "tag" => Some(Role::Nap),
            "merge" => Some(Role::Merge),
            "ask" => Some(Role::Ask),
            "subagent" => Some(Role::Subagent),
            "worker" => Some(Role::Worker),
            "verify" => Some(Role::Verify),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Role::Main => "main",
            Role::Nap => "nap",
            Role::Merge => "merge",
            Role::Ask => "ask",
            Role::Subagent => "subagent",
            Role::Worker => "worker",
            Role::Verify => "verify",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    pub store: Option<String>,
    pub harness: Option<String>,
    pub model: Option<String>,
    pub ticket: Option<String>,
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dim {
    Kind,
    Store,
    Harness,
    Model,
    Ticket,
    Run,
    Thread,
    SendIt,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub line: UsageLine,
    pub source: Source,
    pub role: Role,
    pub at: DateTime<Utc>,
    pub window: Option<usize>,
    pub id_ticket: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Ledger {
    pub entries: Vec<Entry>,
    pub malformed: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Group {
    pub key: String,
    pub metered: usize,
    pub unmetered: usize,
    pub tokens: Tokens,
    pub est: Usd,
    pub excluded: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Report {
    pub groups: Vec<Group>,
    pub total: Group,
    pub malformed: usize,
}

pub fn parse_bound<Tz: TimeZone>(text: &str, zone: &Tz) -> Option<DateTime<Utc>> {
    if let Some(at) = instant(text) {
        return Some(at);
    }
    let midnight = NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .ok()?
        .and_time(NaiveTime::MIN);
    zone.from_local_datetime(&midnight)
        .earliest()
        .map(|at| at.with_timezone(&Utc))
}

const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

pub fn weekday(day: &str) -> Option<&'static str> {
    let date = NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()?;
    WEEKDAYS
        .get(date.weekday().num_days_from_monday() as usize)
        .copied()
}

pub fn is_excluded(line: &UsageLine) -> bool {
    line.harness.as_deref() == Some(HarnessId::Codex.as_str())
        && line.per_thread_usage != Some(true)
}

pub fn label_excluded(cost: String, excluded: usize, metered: usize) -> String {
    if excluded == 0 {
        cost
    } else if excluded == metered {
        EXCLUDED.to_string()
    } else {
        format!("{cost} + {EXCLUDED}")
    }
}

pub(crate) fn partition<'a, K: Ord>(
    entries: impl Iterator<Item = &'a Entry>,
    key: impl Fn(&Entry) -> K,
) -> BTreeMap<K, Vec<&'a Entry>> {
    let mut groups: BTreeMap<K, Vec<&Entry>> = BTreeMap::new();
    for entry in entries {
        groups.entry(key(entry)).or_default().push(entry);
    }
    groups
}

impl Group {
    pub fn cache_hit_rate(&self) -> Option<f64> {
        let tokens = self.tokens;
        let prompt = tokens.cache_read as f64 + tokens.cache_write as f64 + tokens.input as f64;
        (prompt > 0.0).then(|| tokens.cache_read as f64 / prompt)
    }

    pub fn state(&self) -> Option<&'static str> {
        if self.metered == 0 {
            Some(NO_DATA)
        } else if self.all_excluded() {
            Some(EXCLUDED)
        } else if self.est.known.is_none() {
            Some(NO_PRICE)
        } else {
            None
        }
    }

    pub fn line(&self) -> String {
        match self.state() {
            Some(state) => format!("{}: {state}", self.key),
            None => format!("{} {}", self.key, self.cost_label()),
        }
    }

    pub fn cost_label(&self) -> String {
        self.with_excluded(self.cost_text())
    }

    pub fn all_excluded(&self) -> bool {
        self.excluded > 0 && self.excluded == self.metered
    }

    pub fn with_excluded(&self, cost: String) -> String {
        label_excluded(cost, self.excluded, self.metered)
    }

    pub fn partly_priced(&self) -> bool {
        self.est.missing
    }

    fn cost_text(&self) -> String {
        dollars(self.est).unwrap_or_default()
    }

    fn add(&mut self, entry: &Entry, usd: Option<Usd>) {
        self.metered += 1;
        self.tokens = self.tokens.plus(Tokens::of(&entry.line));
        match usd {
            Some(usd) => self.est = self.est.plus(usd),
            None => self.excluded += 1,
        }
    }

    fn merged(self, other: &Group) -> Group {
        Group {
            key: self.key,
            metered: self.metered + other.metered,
            unmetered: self.unmetered + other.unmetered,
            tokens: self.tokens.plus(other.tokens),
            est: self.est.plus(other.est),
            excluded: self.excluded + other.excluded,
        }
    }
}

enum Parsed {
    Entry(Box<Entry>),
    Skipped,
    Malformed,
}

fn parsed(text: &str, windows: &[WorkerWindow], keys: &TicketKeys) -> Parsed {
    let Ok(line) = serde_json::from_str::<UsageLine>(text) else {
        return Parsed::Malformed;
    };
    let Some(at) = instant(&line.at) else {
        return Parsed::Malformed;
    };
    let (Some(source), Some(role)) = (Source::of(&line), Role::of(&line.kind)) else {
        return Parsed::Skipped;
    };
    let window = (role == Role::Worker)
        .then(|| {
            window_position(
                windows,
                line.store.as_deref(),
                line.worker_id.as_deref()?,
                at,
            )
        })
        .flatten();
    let id_ticket = (role == Role::Worker)
        .then(|| resolve_ticket(line.worker_id.as_deref()?, None, keys))
        .flatten()
        .map(|ticket| ticket.key);
    Parsed::Entry(Box::new(Entry {
        line,
        source,
        role,
        at,
        window,
        id_ticket,
    }))
}

pub fn parse(usage: &str, windows: &[WorkerWindow], keys: &TicketKeys) -> Ledger {
    let mut ledger = Ledger::default();
    for text in usage.lines().filter(|text| !text.trim().is_empty()) {
        match parsed(text, windows, keys) {
            Parsed::Entry(entry) => ledger.entries.push(*entry),
            Parsed::Skipped => {}
            Parsed::Malformed => ledger.malformed += 1,
        }
    }
    let lines = normalize_costs(
        ledger
            .entries
            .iter_mut()
            .map(|entry| std::mem::take(&mut entry.line))
            .collect(),
    );
    for (entry, line) in ledger.entries.iter_mut().zip(lines) {
        entry.line = line;
    }
    ledger
}

fn ticket_of<'a>(entry: &'a Entry, windows: &'a [WorkerWindow]) -> Option<&'a str> {
    entry
        .line
        .ticket
        .as_deref()
        .or_else(|| {
            entry
                .window
                .and_then(|position| windows.get(position))
                .and_then(|window| window.ticket.as_deref())
        })
        .or(entry.id_ticket.as_deref())
}

fn wants(wanted: Option<&str>, actual: Option<&str>) -> bool {
    wanted.is_none_or(|wanted| actual == Some(wanted))
}

pub(super) fn chat_harness(harness: Option<&str>) -> &str {
    let name = harness
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(UNKNOWN);
    MemoryHarness::parse(name).map_or(name, |known| known.caps().harness)
}

fn wants_harness(entry: &Entry, filter: &Filter) -> bool {
    let Some(wanted) = filter.harness.as_deref() else {
        return true;
    };
    if wanted == entry.source.label() {
        return true;
    }
    if entry.role != Role::Main {
        return false;
    }
    let harness = chat_harness(entry.line.harness.as_deref());
    wanted.strip_prefix("main/") == Some(harness)
        || (filter.kind.as_deref() == Some("main") && wanted == harness)
}

pub(super) fn admits(entry: &Entry, filter: &Filter, windows: &[WorkerWindow]) -> bool {
    filter.since.is_none_or(|since| entry.at >= since)
        && filter.until.is_none_or(|until| entry.at < until)
        && wants(filter.store.as_deref(), entry.line.store.as_deref())
        && wants_harness(entry, filter)
        && wants(
            filter.model.as_deref().map(strip_openai_prefix),
            entry.line.model.as_deref().map(strip_openai_prefix),
        )
        && wants(filter.kind.as_deref(), Some(entry.role.label()))
        && wants(
            filter.ticket.as_deref(),
            Some(ticket_of(entry, windows).unwrap_or(UNKNOWN)),
        )
}

pub fn thread_of_store(store: &str) -> Option<ThreadId> {
    let path = Path::new(store);
    let parent = path.parent()?;
    (parent.file_name()? == "threads")
        .then(|| ThreadId::parse(path.file_name()?.to_str()?).ok())
        .flatten()
}

fn thread_key(store: Option<&str>) -> SortKey {
    named(
        store
            .map(|store| thread_of_store(store).map_or_else(|| "main".to_string(), String::from))
            .as_deref(),
    )
}

fn named(value: Option<&str>) -> SortKey {
    value.map_or_else(|| (1, UNKNOWN.to_string()), |value| (0, value.to_string()))
}

fn source_key(source: &Source) -> SortKey {
    let rank = match source {
        Source::Main => 0,
        Source::Nap => 1,
        Source::Ask => 2,
        Source::Subagent => 3,
        Source::Worker(_) => 4,
    };
    (rank, source.label().to_string())
}

fn role_key(role: Role) -> SortKey {
    (role as u8, role.label().to_string())
}

fn key_of(dim: Dim, entry: &Entry, windows: &[WorkerWindow]) -> SortKey {
    match dim {
        Dim::Kind => role_key(entry.role),
        Dim::Harness => source_key(&entry.source),
        Dim::Store => named(entry.line.store.as_deref()),
        Dim::Model => (
            0,
            entry
                .line
                .model
                .as_deref()
                .map_or(MODEL_MISSING, strip_openai_prefix)
                .to_string(),
        ),
        Dim::Ticket => named(ticket_of(entry, windows)),
        Dim::Run => named(entry.line.run.as_deref()),
        Dim::Thread => thread_key(entry.line.store.as_deref()),
        Dim::SendIt => named(entry.line.send_it_run.as_ref().map(SendItRunId::as_str)),
    }
}

fn admits_window(window: &WorkerWindow, filter: &Filter) -> bool {
    filter.since.is_none_or(|since| window.start >= since)
        && filter.until.is_none_or(|until| window.start < until)
        && filter.store.is_none()
        && filter.model.is_none()
        && wants(filter.harness.as_deref(), Some(HarnessId::Cursor.as_str()))
        && wants(filter.kind.as_deref(), Some(Role::Worker.label()))
        && wants(
            filter.ticket.as_deref(),
            Some(window.ticket.as_deref().unwrap_or(UNKNOWN)),
        )
}

fn unmetered_keys(
    dim: Dim,
    ledger: &Ledger,
    windows: &[WorkerWindow],
    filter: &Filter,
) -> Vec<SortKey> {
    let joined: HashSet<usize> = ledger
        .entries
        .iter()
        .filter_map(|entry| entry.window)
        .collect();
    windows
        .iter()
        .enumerate()
        .filter(|(position, window)| {
            window.harness == HarnessId::Cursor.as_str()
                && !joined.contains(position)
                && admits_window(window, filter)
        })
        .filter_map(|(_, window)| match dim {
            Dim::Harness => Some(source_key(&Source::Worker(window.harness.clone()))),
            Dim::Kind => Some(role_key(Role::Worker)),
            Dim::Ticket => Some(named(window.ticket.as_deref())),
            Dim::Store | Dim::Model | Dim::Run | Dim::Thread | Dim::SendIt => None,
        })
        .collect()
}

fn priced(line: &UsageLine, pricing: &Pricing, table: &PriceTable) -> Option<Usd> {
    (!is_excluded(line)).then(|| computed_usd(line, pricing, table))
}

fn dollars(usd: Usd) -> Option<String> {
    let priced = format!("${:.2} {EST}", usd.known?);
    Some(if usd.missing {
        format!("{priced} + {NO_PRICE}")
    } else {
        priced
    })
}

fn slot(groups: &mut BTreeMap<SortKey, Group>, key: SortKey) -> &mut Group {
    let label = key.1.clone();
    groups.entry(key).or_insert_with(|| Group {
        key: label,
        ..Group::default()
    })
}

fn report(
    ledger: &Ledger,
    pricing: &Pricing,
    unmetered: Vec<SortKey>,
    admit: impl Fn(&Entry) -> bool,
    key: impl Fn(&Entry) -> SortKey,
) -> Report {
    let table = builtin_prices(pricing.provider);
    let mut groups: BTreeMap<SortKey, Group> = BTreeMap::new();
    for key in unmetered {
        slot(&mut groups, key).unmetered += 1;
    }
    let admitted = ledger.entries.iter().filter(|entry| admit(entry));
    for (key, entries) in partition(admitted, key) {
        let group = slot(&mut groups, key);
        for entry in entries {
            group.add(entry, priced(&entry.line, pricing, &table));
        }
    }
    let groups: Vec<Group> = groups.into_values().collect();
    let total = groups.iter().fold(
        Group {
            key: TOTAL.to_string(),
            ..Group::default()
        },
        Group::merged,
    );
    Report {
        groups,
        total,
        malformed: ledger.malformed,
    }
}

pub fn group_by(
    dim: Dim,
    ledger: &Ledger,
    windows: &[WorkerWindow],
    filter: &Filter,
    pricing: &Pricing,
) -> Report {
    report(
        ledger,
        pricing,
        unmetered_keys(dim, ledger, windows, filter),
        |entry| admits(entry, filter, windows),
        |entry| key_of(dim, entry, windows),
    )
}

pub(super) fn harness_report(
    ledger: &Ledger,
    windows: &[WorkerWindow],
    filter: &Filter,
    pricing: &Pricing,
) -> Report {
    report(
        ledger,
        pricing,
        unmetered_keys(Dim::Harness, ledger, windows, filter),
        |entry| admits(entry, filter, windows),
        |entry| {
            if entry.role == Role::Main {
                (
                    0,
                    format!("main/{}", chat_harness(entry.line.harness.as_deref())),
                )
            } else {
                source_key(&entry.source)
            }
        },
    )
}

pub fn daily<Tz: TimeZone>(
    ledger: &Ledger,
    windows: &[WorkerWindow],
    filter: &Filter,
    zone: &Tz,
    pricing: &Pricing,
) -> Report {
    report(
        ledger,
        pricing,
        Vec::new(),
        |entry| admits(entry, filter, windows),
        |entry| (0, entry.at.with_timezone(zone).date_naive().to_string()),
    )
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod normalize_view_tests;
