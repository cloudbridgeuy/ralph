mod drop_all;
use crate::chat_thread_auto::is_close_report;
use crate::worker::{chat_message, Report};
use chrono::{DateTime, Utc};
pub use drop_all::DropAll;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;
use std::num::{NonZeroU64, NonZeroUsize};
use std::path::Path;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position(pub(crate) NonZeroUsize);

impl Position {
    fn index(self) -> usize {
        self.0.get() - 1
    }
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl FromStr for Position {
    type Err = std::num::ParseIntError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        s.parse().map(Self)
    }
}

pub fn inbox_positions(count: usize) -> Vec<Position> {
    (0..count)
        .map(|index| Position(NonZeroUsize::MIN.saturating_add(index)))
        .collect()
}

pub fn listed_positions(text: &str) -> Option<Vec<Position>> {
    if text.trim() == "No reports." {
        return Some(Vec::new());
    }
    let mut positions = Vec::new();
    for line in text.lines() {
        let first = line.split_whitespace().next()?;
        let position: Position = first.strip_prefix('#')?.parse().ok()?;
        if position.index() != positions.len() {
            return None;
        }
        positions.push(position);
    }
    (!positions.is_empty()).then_some(positions)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ArrivalName(String);

impl ArrivalName {
    pub fn from_path(path: &Path) -> Option<Self> {
        path.file_name()
            .map(|name| Self(name.to_string_lossy().into_owned()))
    }
}

#[derive(Debug, Clone)]
pub struct Arrival {
    pub name: ArrivalName,
    pub report: Report,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct InboxId(NonZeroU64);

impl InboxId {
    pub const FIRST: Self = Self(NonZeroU64::MIN);

    fn stored(raw: &serde_json::Value) -> Option<Self> {
        let raw = u32::try_from(raw.as_u64()?).ok()?;
        NonZeroU64::new(u64::from(raw)).map(Self)
    }

    fn after(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

impl fmt::Display for InboxId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl FromStr for InboxId {
    type Err = std::num::ParseIntError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        s.parse().map(Self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub id: InboxId,
    pub source: ArrivalName,
    pub report: Report,
}

#[derive(Debug)]
pub enum DecodeError {
    NotJson(serde_json::Error),
    MissingEntries,
    EntriesNotArray,
    BadEntry(serde_json::Error),
    BadMessage(serde_json::Error),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotJson(error) => write!(f, "not valid JSON: {error}"),
            Self::MissingEntries => write!(f, "missing `entries` array"),
            Self::EntriesNotArray => write!(f, "`entries` is not an array"),
            Self::BadEntry(error) => write!(f, "malformed ledger entry: {error}"),
            Self::BadMessage(error) => write!(f, "malformed message: {error}"),
        }
    }
}

impl std::error::Error for DecodeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NotJson(error) | Self::BadEntry(error) | Self::BadMessage(error) => Some(error),
            Self::MissingEntries | Self::EntriesNotArray => None,
        }
    }
}

#[derive(Debug)]
pub struct Skipped {
    pub index: Option<usize>,
    pub source: Option<String>,
    pub reason: DecodeError,
}

impl fmt::Display for Skipped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.index, self.source.as_deref()) {
            (Some(index), Some(source)) => {
                write!(f, "entry #{} ({source}): {}", index + 1, self.reason)
            }
            (Some(index), None) => write!(f, "entry #{}: {}", index + 1, self.reason),
            (None, Some(source)) => write!(f, "{source}: {}", self.reason),
            (None, None) => write!(f, "{}", self.reason),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Ledger {
    next_id: InboxId,
    entries: Vec<Entry>,
}

impl Default for Ledger {
    fn default() -> Self {
        Self {
            next_id: InboxId::FIRST,
            entries: Vec::new(),
        }
    }
}

#[derive(Deserialize)]
struct StoredEntry {
    source: ArrivalName,
    #[serde(default)]
    read: bool,
    report: Report,
}

pub fn decode_message(bytes: &[u8]) -> Result<Report, DecodeError> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(DecodeError::NotJson)?;
    serde_json::from_value(value).map_err(DecodeError::BadMessage)
}

impl Ledger {
    pub fn decode(bytes: &[u8]) -> (Self, Vec<Skipped>) {
        let value: serde_json::Value = match serde_json::from_slice(bytes) {
            Ok(value) => value,
            Err(error) => {
                return (
                    Self::default(),
                    vec![Skipped {
                        index: None,
                        source: None,
                        reason: DecodeError::NotJson(error),
                    }],
                );
            }
        };
        let (stored_next, items) = match value {
            serde_json::Value::Object(mut map) => match map.remove("entries") {
                Some(serde_json::Value::Array(items)) => {
                    (map.get("next_id").and_then(InboxId::stored), items)
                }
                Some(_) => {
                    return (
                        Self::default(),
                        vec![Skipped {
                            index: None,
                            source: None,
                            reason: DecodeError::EntriesNotArray,
                        }],
                    );
                }
                None => {
                    return (
                        Self::default(),
                        vec![Skipped {
                            index: None,
                            source: None,
                            reason: DecodeError::MissingEntries,
                        }],
                    );
                }
            },
            serde_json::Value::Null
            | serde_json::Value::Bool(_)
            | serde_json::Value::Number(_)
            | serde_json::Value::String(_)
            | serde_json::Value::Array(_) => {
                return (
                    Self::default(),
                    vec![Skipped {
                        index: None,
                        source: None,
                        reason: DecodeError::MissingEntries,
                    }],
                );
            }
        };
        let mut loaded = Vec::new();
        let mut skipped = Vec::new();
        for (index, raw) in items.into_iter().enumerate() {
            let source = raw
                .get("source")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            let id = raw.get("id").and_then(InboxId::stored);
            match serde_json::from_value::<StoredEntry>(raw) {
                Ok(entry) if entry.read => {}
                Ok(entry) => loaded.push((id, entry)),
                Err(error) => skipped.push(Skipped {
                    index: Some(index),
                    source,
                    reason: DecodeError::BadEntry(error),
                }),
            }
        }
        (Self::numbered(stored_next, loaded), skipped)
    }

    fn numbered(stored_next: Option<InboxId>, loaded: Vec<(Option<InboxId>, StoredEntry)>) -> Self {
        let past_largest = loaded.iter().filter_map(|(id, _)| *id).max();
        let mut ledger = Self {
            next_id: stored_next
                .max(past_largest.map(InboxId::after))
                .unwrap_or(InboxId::FIRST),
            entries: Vec::new(),
        };
        let mut taken = BTreeSet::new();
        for (stored, entry) in loaded {
            let id = stored
                .filter(|id| taken.insert(*id))
                .unwrap_or_else(|| ledger.claim_id());
            ledger.entries.push(Entry {
                id,
                source: entry.source,
                report: entry.report,
            });
        }
        ledger
    }

    fn claim_id(&mut self) -> InboxId {
        let id = self.next_id;
        self.next_id = id.after();
        id
    }

    pub fn ingest(&mut self, arrivals: impl IntoIterator<Item = Arrival>) {
        for Arrival { name, report } in arrivals {
            let known = self
                .entries
                .iter()
                .any(|entry| entry.source == name && entry.report == report);
            if !known {
                let id = self.claim_id();
                self.entries.push(Entry {
                    id,
                    source: name,
                    report,
                });
            }
        }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn find(&self, pick: Pick) -> Option<&Entry> {
        match pick {
            Pick::At(position) => self.entries.get(position.index()),
            Pick::Id(id) => self.entries.iter().find(|entry| entry.id == id),
        }
    }

    pub fn remove(&mut self, id: InboxId) -> Option<Entry> {
        let index = self.entries.iter().position(|entry| entry.id == id)?;
        Some(self.entries.remove(index))
    }

    pub fn reports(&self) -> Vec<Report> {
        self.entries.iter().map(|e| e.report.clone()).collect()
    }

    pub fn drop_worker(&mut self, worker: &str) -> Vec<Entry> {
        let (dropped, kept): (Vec<Entry>, Vec<Entry>) =
            std::mem::take(&mut self.entries).into_iter().partition(
                |e| matches!(e.report.from.addresses().as_slice(), [only] if only == worker),
            );
        self.entries = kept;
        dropped
    }

    pub fn take_closes(&mut self) -> Vec<Report> {
        let (closes, rest): (Vec<Entry>, Vec<Entry>) = std::mem::take(&mut self.entries)
            .into_iter()
            .partition(|e| is_close_report(&e.report));
        self.entries = rest;
        closes.into_iter().map(|e| e.report).collect()
    }

    pub fn take(&mut self, selection: Selection) -> Vec<Entry> {
        let found = match selection {
            Selection::All => return std::mem::take(&mut self.entries),
            Selection::Next => self.entries.first(),
            Selection::One(pick) => self.find(pick),
        };
        found
            .map(|e| e.id)
            .and_then(|id| self.remove(id))
            .into_iter()
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    At(Position),
    Id(InboxId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selection {
    All,
    Next,
    One(Pick),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadTurn {
    pub logged: Vec<String>,
    pub message: String,
}

pub fn unread_turn(selection: Selection, reports: &[Report]) -> Result<UnreadTurn, String> {
    if reports.is_empty() {
        return Err(match selection {
            Selection::All | Selection::Next => "No unread reports.".to_string(),
            Selection::One(Pick::Id(_)) => {
                "That report left the queue. /inbox list shows the queue.".to_string()
            }
            Selection::One(Pick::At(position)) => {
                format!("No report {position}. /inbox list shows the queue.")
            }
        });
    }
    Ok(UnreadTurn {
        logged: reports
            .iter()
            .map(|report| chat_message(std::slice::from_ref(report)))
            .collect(),
        message: chat_message(reports),
    })
}

pub fn drop_log_line(entry: &Entry, now: DateTime<Utc>) -> String {
    serde_json::json!({
        "timestamp": now.to_rfc3339(),
        "worker": entry.report.from,
        "status": entry.report.status,
        "text": entry.report.text,
    })
    .to_string()
}

pub fn age(at: &str, now: DateTime<Utc>) -> String {
    let Ok(at) = DateTime::parse_from_rfc3339(at) else {
        return "?".to_string();
    };
    let secs = (now - at.with_timezone(&Utc)).num_seconds().max(0);
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86400),
    }
}

pub fn list(entries: &[Entry], now: DateTime<Utc>) -> String {
    if entries.is_empty() {
        return "No reports.".to_string();
    }
    let rows: Vec<[String; 4]> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            [
                format!("#{}", i + 1),
                e.report.from.to_string(),
                e.report.status.to_string(),
                age(&e.report.at.to_rfc3339(), now),
            ]
        })
        .collect();
    let widths: [usize; 3] =
        std::array::from_fn(|i| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0));
    rows.iter()
        .map(|r| {
            format!(
                "{:<w0$}  {:<w1$}  {:<w2$}  {}",
                r[0],
                r[1],
                r[2],
                r[3],
                w0 = widths[0],
                w1 = widths[1],
                w2 = widths[2],
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::{ReportStatus, WorkerId};
    use ids::{numbering, saved_ids};
    mod ids;
    fn name(source: &str) -> ArrivalName {
        ArrivalName::from_path(Path::new(source)).unwrap()
    }
    fn arrived(source: &str, report: Report) -> Arrival {
        Arrival {
            name: name(source),
            report,
        }
    }
    fn arrival(source: &str) -> Arrival {
        arrived(
            source,
            Report::from_worker(
                &WorkerId::parse("A").unwrap(),
                chrono::DateTime::UNIX_EPOCH,
                ReportStatus::Done,
                source.to_string(),
            ),
        )
    }
    fn pos(n: usize) -> Position {
        n.to_string().parse().unwrap()
    }
    fn sources(ledger: &Ledger) -> Vec<&str> {
        ledger.entries.iter().map(|e| e.source.0.as_str()).collect()
    }
    fn entry(worker: &str, at: &str) -> Entry {
        Entry {
            id: InboxId::FIRST,
            source: name(worker),
            report: Report::from_worker(
                &WorkerId::parse(worker).unwrap(),
                at.parse().unwrap(),
                ReportStatus::Done,
                String::new(),
            ),
        }
    }
    fn now() -> DateTime<Utc> {
        "2026-01-10T00:00:00Z".parse().unwrap()
    }

    #[test]
    fn drop_worker_removes_only_that_workers_entries_in_order() {
        let mut ledger = Ledger::default();
        ledger.ingest(vec![
            arrived("1", entry("A", "2026-01-01T00:00:01Z").report),
            arrived("2", entry("B", "2026-01-01T00:00:02Z").report),
            arrived("3", entry("A", "2026-01-01T00:00:03Z").report),
        ]);
        let dropped = ledger.drop_worker("A");
        let times: Vec<String> = dropped.iter().map(|e| e.report.at.to_string()).collect();
        assert_eq!(
            times,
            ["2026-01-01 00:00:01 UTC", "2026-01-01 00:00:03 UTC"]
        );
        assert_eq!(sources(&ledger), ["2"]);
        assert!(ledger.drop_worker("A").is_empty());
    }

    #[test]
    fn drop_worker_keeps_a_notice_that_names_other_workers() {
        let notice = |from: &str| Report {
            from: crate::worker::Sender::parse(from).unwrap(),
            ..entry("A", "2026-01-01T00:00:01Z").report
        };
        let mut ledger = Ledger::default();
        ledger.ingest(vec![
            arrived("1", notice("server:A")),
            arrived("2", notice("server:A,B")),
        ]);
        ledger.drop_worker("A");
        assert_eq!(sources(&ledger), ["2"]);
    }

    #[test]
    fn ingest_skips_known_sources() {
        let mut ledger = Ledger::default();
        ledger.ingest(vec![arrival("a"), arrival("b")]);
        ledger.ingest(vec![arrival("b"), arrival("c")]);
        assert_eq!(sources(&ledger), ["a", "b", "c"]);
    }

    #[test]
    fn ingest_keeps_a_different_report_under_a_known_source() {
        let mut ledger = Ledger::default();
        let first = arrival("a").report;
        let second = Report {
            text: "second".to_string(),
            ..first.clone()
        };
        ledger.ingest(vec![arrived("a", first.clone())]);
        ledger.ingest(vec![arrived("a", second.clone())]);
        assert_eq!(ledger.reports(), [first, second]);
    }

    #[test]
    fn a_path_with_no_file_name_makes_no_arrival_name() {
        for path in ["", "/", "inbox/.."] {
            assert_eq!(ArrivalName::from_path(Path::new(path)), None, "{path}");
        }
    }

    #[test]
    fn an_arrival_name_is_the_file_name_of_the_path() {
        let name = name("store/inbox/a.json");
        assert_eq!(serde_json::to_value(name).unwrap(), "a.json");
    }

    #[test]
    fn ingest_takes_typed_arrivals_and_keeps_one_per_name_and_report() {
        let mut ledger = Ledger::default();
        let other = arrived("a", arrival("b").report);
        ledger.ingest(
            [arrival("a"), arrival("a"), other, arrival("b")]
                .into_iter()
                .filter(|_| true),
        );
        assert_eq!(sources(&ledger), ["a", "a", "b"]);
    }

    #[test]
    fn a_stored_source_string_loads_and_saves_unchanged() {
        let report = serde_json::json!({"worker": "A", "at": "2026-01-01T00:00:00Z", "status": "done", "text": ""});
        let raw = serde_json::json!({
            "entries": [
                {"source": "a.json", "report": report},
                {"source": "", "report": report},
            ],
        });
        let (ledger, skipped) = Ledger::decode(&serde_json::to_vec(&raw).unwrap());
        assert!(skipped.is_empty());
        let saved = serde_json::to_value(&ledger).unwrap();
        assert_eq!(saved["entries"][0]["source"], "a.json");
        assert_eq!(saved["entries"][1]["source"], "");
    }

    #[test]
    fn position_parses_positive_numbers_only() {
        assert_eq!("12".parse::<Position>().unwrap().to_string(), "12");
        for bad in ["0", "-1", "x", ""] {
            assert!(bad.parse::<Position>().is_err(), "{bad}");
        }
    }

    #[test]
    fn find_by_position_removes_nothing() {
        let mut ledger = Ledger::default();
        ledger.ingest(vec![arrival("a"), arrival("b")]);
        assert_eq!(ledger.find(Pick::At(pos(2))).unwrap().source, name("b"));
        assert!(ledger.find(Pick::At(pos(3))).is_none());
        assert_eq!(ledger.reports().len(), 2);
        assert_eq!(sources(&ledger), ["a", "b"]);
    }

    #[test]
    fn remove_shifts_later_positions() {
        let mut ledger = Ledger::default();
        ledger.ingest(vec![arrival("a"), arrival("b"), arrival("c")]);
        let second = ledger.entries[1].id;
        assert_eq!(ledger.remove(second).unwrap().source, name("b"));
        assert!(ledger.remove(second).is_none());
        assert_eq!(ledger.find(Pick::At(pos(2))).unwrap().source, name("c"));
    }

    #[test]
    fn a_number_and_an_id_pick_the_same_report() {
        let mut ledger = Ledger::default();
        ledger.ingest([arrival("a"), arrival("b"), arrival("c")]);
        ledger.take(Selection::Next);
        let by_number = ledger.find(Pick::At(pos(1))).unwrap().clone();
        assert_eq!(by_number.source, name("b"));
        assert_eq!(ledger.find(Pick::Id(by_number.id)), Some(&by_number));
        assert_eq!(
            ledger.take(Selection::One(Pick::Id(by_number.id))),
            std::slice::from_ref(&by_number)
        );
        assert!(ledger.find(Pick::Id(by_number.id)).is_none());
        assert_eq!(sources(&ledger), ["c"]);
    }

    #[test]
    fn take_none_empties_the_queue_and_new_arrivals_start_at_one() {
        let mut ledger = Ledger::default();
        ledger.ingest(vec![arrival("a"), arrival("b")]);
        let texts: Vec<_> = ledger
            .take(Selection::All)
            .into_iter()
            .map(|e| e.report.text)
            .collect();
        assert_eq!(texts, ["a", "b"]);
        assert!(ledger.entries().is_empty());
        ledger.ingest(vec![arrival("c")]);
        assert_eq!(ledger.find(Pick::At(pos(1))).unwrap().source, name("c"));
    }

    #[test]
    fn take_some_returns_that_report_and_shifts_later_positions() {
        let mut ledger = Ledger::default();
        ledger.ingest(vec![arrival("a"), arrival("b"), arrival("c")]);
        let texts: Vec<_> = ledger
            .take(Selection::One(Pick::At(pos(2))))
            .into_iter()
            .map(|e| e.report.text)
            .collect();
        assert_eq!(texts, ["b"]);
        assert_eq!(sources(&ledger), ["a", "c"]);
        assert_eq!(ledger.find(Pick::At(pos(2))).unwrap().source, name("c"));
    }

    #[test]
    fn take_missing_position_returns_nothing_and_keeps_the_queue() {
        let mut ledger = Ledger::default();
        ledger.ingest(vec![arrival("a")]);
        assert!(ledger.take(Selection::One(Pick::At(pos(2)))).is_empty());
        assert_eq!(sources(&ledger), ["a"]);
    }

    #[test]
    fn take_next_takes_the_oldest_and_tolerates_an_empty_ledger() {
        let mut ledger = Ledger::default();
        assert!(ledger.take(Selection::Next).is_empty());
        ledger.ingest(vec![arrival("a"), arrival("b")]);
        let texts: Vec<_> = ledger
            .take(Selection::Next)
            .into_iter()
            .map(|e| e.report.text)
            .collect();
        assert_eq!(texts, ["a"]);
        assert_eq!(sources(&ledger), ["b"]);
    }

    #[test]
    fn unread_turn_of_nothing_names_the_selection() {
        let err = |s| unread_turn(s, &[]).unwrap_err();
        assert_eq!(err(Selection::All), "No unread reports.");
        assert_eq!(err(Selection::Next), "No unread reports.");
        assert_eq!(
            err(Selection::One(Pick::At(pos(3)))),
            "No report 3. /inbox list shows the queue."
        );
    }

    #[test]
    fn a_held_report_that_left_the_queue_says_so() {
        let gone = Selection::One(Pick::Id(InboxId::FIRST));
        assert_eq!(
            unread_turn(gone, &[]).unwrap_err(),
            "That report left the queue. /inbox list shows the queue."
        );
    }

    #[test]
    fn unread_turn_logs_each_report_and_sends_them_together() {
        let reports = vec![arrival("a").report, arrival("b").report];
        let turn = unread_turn(Selection::All, &reports).unwrap();
        assert_eq!(turn.logged.len(), 2);
        assert_eq!(turn.logged[1], chat_message(&reports[1..]));
        assert_eq!(turn.message, chat_message(&reports));
    }

    #[test]
    fn old_ledger_drops_read_entries_and_ignores_unknown_fields() {
        let report = |t: &str| serde_json::json!({"worker": "A", "at": "2026-01-01T00:00:00Z", "status": "done", "text": t});
        let old = serde_json::json!({
            "next_id": 4,
            "entries": [
                {"id": 1, "source": "a", "read": true, "report": report("a")},
                {"id": 2, "source": "b", "read": false, "report": report("b")},
                {"id": 3, "source": "c", "report": report("c")},
            ],
        });
        let (ledger, skipped) = Ledger::decode(&serde_json::to_vec(&old).unwrap());
        assert!(skipped.is_empty());
        assert_eq!(sources(&ledger), ["b", "c"]);
        assert_eq!(saved_ids(&ledger), numbering(4, &[2, 3]));
    }

    #[test]
    fn serde_round_trip_uses_the_new_shape() {
        let mut ledger = Ledger::default();
        ledger.ingest(vec![arrival("a"), arrival("b")]);
        let value = serde_json::to_value(&ledger).unwrap();
        let sorted_keys = |value: &serde_json::Value| {
            let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
            keys.sort();
            keys
        };
        assert_eq!(sorted_keys(&value), ["entries", "next_id"]);
        assert_eq!(
            sorted_keys(&value["entries"][0]),
            ["id", "report", "source"]
        );
        let (decoded, skipped) = Ledger::decode(&serde_json::to_vec(&value).unwrap());
        assert!(skipped.is_empty());
        assert_eq!(decoded, ledger);
    }

    #[test]
    fn drop_log_line_has_no_id() {
        let line = drop_log_line(
            &entry("A", "2026-01-01T00:00:00Z"),
            "2026-01-02T03:04:05Z".parse().unwrap(),
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&line).unwrap(),
            serde_json::json!({
                "timestamp": "2026-01-02T03:04:05+00:00",
                "worker": "A",
                "status": "done",
                "text": "",
            })
        );
    }

    #[test]
    fn list_round_trips_completion_positions() {
        for count in [0, 1, 10] {
            let entries = vec![entry("A", "2026-01-09T23:59:30Z"); count];
            let text = list(&entries, now());
            assert_eq!(listed_positions(&text), Some(inbox_positions(count)));
        }
    }

    #[test]
    fn list_of_nothing_says_so() {
        assert_eq!(list(&[], now()), "No reports.");
    }

    #[test]
    fn list_numbers_by_position_and_pads_columns() {
        let mut entries: Vec<_> = (0..9).map(|_| entry("A", "2026-01-09T23:59:30Z")).collect();
        entries.push(entry("GUZ-1", "2026-01-09T23:00:00Z"));
        let out = list(&entries, now());
        let lines: Vec<_> = out.lines().collect();
        assert_eq!(lines[0], "#1   A      done  30s");
        assert_eq!(lines[9], "#10  GUZ-1  done  1h");
    }

    #[test]
    fn age_picks_unit_and_clamps() {
        let at = |s| age(s, now());
        assert_eq!(at("2026-01-09T23:59:59Z"), "1s");
        assert_eq!(at("2026-01-09T23:58:00Z"), "2m");
        assert_eq!(at("2026-01-09T20:00:00Z"), "4h");
        assert_eq!(at("2026-01-07T00:00:00Z"), "3d");
        assert_eq!(at("2026-01-10T01:00:00Z"), "0s");
        assert_eq!(at("t"), "?");
    }

    #[test]
    fn take_closes_removes_only_thread_closed_reports() {
        use crate::chat_thread::{AutoMode, ThreadId};
        use crate::chat_thread_auto::{split_close_reports, thread_closed_report};
        let closed = thread_closed_report(
            &ThreadId::parse("side").unwrap(),
            AutoMode::Merge,
            chrono::DateTime::UNIX_EPOCH,
        );
        let mut ledger = Ledger::default();
        ledger.ingest(vec![
            arrival("a"),
            arrived("c", closed.clone()),
            arrival("b"),
        ]);
        assert_eq!(ledger.take_closes(), vec![closed.clone()]);
        assert_eq!(sources(&ledger), ["a", "b"]);

        let mut only = Ledger::default();
        only.ingest(vec![arrived("c", closed)]);
        let (_, rest) = split_close_reports(
            only.take(Selection::All)
                .into_iter()
                .map(|e| e.report)
                .collect(),
        );
        assert!(unread_turn(Selection::All, &rest).is_err());
    }

    #[test]
    fn ledger_with_one_malformed_entry_keeps_the_good_entries() {
        let report = |t: &str| serde_json::json!({"worker": "A", "at": "2026-01-01T00:00:00Z", "status": "done", "text": t});
        let raw = serde_json::json!({
            "entries": [
                {"source": "a", "report": report("a")},
                {"source": "bad", "report": {"worker": "A"}},
                {"source": "b", "report": report("b")},
            ],
        });
        let bytes = serde_json::to_vec(&raw).unwrap();
        let (ledger, skipped) = Ledger::decode(&bytes);
        assert_eq!(sources(&ledger), ["a", "b"]);
        assert_eq!(skipped.len(), 1);
    }

    #[test]
    fn ledger_entry_with_unknown_status_is_skipped() {
        let entry = |source: &str, status: &str| {
            serde_json::json!({
                "source": source,
                "report": {"worker": "A", "at": "2026-01-01T00:00:00Z", "status": status, "text": source},
            })
        };
        let raw = serde_json::json!({
            "entries": [entry("good", "done"), entry("unknown", "failed")],
        });
        let (ledger, skipped) = Ledger::decode(&serde_json::to_vec(&raw).unwrap());
        assert_eq!(sources(&ledger), ["good"]);
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].source.as_deref(), Some("unknown"));
    }

    #[test]
    fn decode_reports_each_skipped_entry() {
        let report = |t: &str| serde_json::json!({"worker": "A", "at": "2026-01-01T00:00:00Z", "status": "done", "text": t});
        let raw = serde_json::json!({
            "entries": [
                {"source": "bad1", "report": {"worker": "A"}},
                {"source": "good", "report": report("ok")},
                42,
            ],
        });
        let bytes = serde_json::to_vec(&raw).unwrap();
        let (ledger, skipped) = Ledger::decode(&bytes);
        assert_eq!(sources(&ledger), ["good"]);
        assert_eq!(skipped.len(), 2);
        assert_eq!(skipped[0].index, Some(0));
        assert_eq!(skipped[0].source.as_deref(), Some("bad1"));
        assert!(match &skipped[0].reason {
            DecodeError::BadEntry(_) => true,
            DecodeError::NotJson(_)
            | DecodeError::MissingEntries
            | DecodeError::EntriesNotArray
            | DecodeError::BadMessage(_) => false,
        });
        assert!(skipped[0].to_string().contains("bad1"));
        assert_eq!(skipped[1].index, Some(2));
        assert_eq!(skipped[1].source, None);
        assert!(match &skipped[1].reason {
            DecodeError::BadEntry(_) => true,
            DecodeError::NotJson(_)
            | DecodeError::MissingEntries
            | DecodeError::EntriesNotArray
            | DecodeError::BadMessage(_) => false,
        });

        let (empty, bad_file) = Ledger::decode(b"not json");
        assert!(empty.entries().is_empty());
        assert_eq!(bad_file.len(), 1);
        assert_eq!(bad_file[0].index, None);
        assert_eq!(bad_file[0].source, None);
        assert!(match &bad_file[0].reason {
            DecodeError::NotJson(_) => true,
            DecodeError::MissingEntries
            | DecodeError::EntriesNotArray
            | DecodeError::BadEntry(_)
            | DecodeError::BadMessage(_) => false,
        });

        let (missing_entries, bad_shape) = Ledger::decode(b"{}");
        assert!(missing_entries.entries().is_empty());
        assert_eq!(bad_shape.len(), 1);
        assert_eq!(bad_shape[0].index, None);
        assert!(match &bad_shape[0].reason {
            DecodeError::MissingEntries => true,
            DecodeError::NotJson(_)
            | DecodeError::EntriesNotArray
            | DecodeError::BadEntry(_)
            | DecodeError::BadMessage(_) => false,
        });

        let (wrong_entries, not_array) = Ledger::decode(br#"{"entries": 42}"#);
        assert!(wrong_entries.entries().is_empty());
        assert_eq!(not_array.len(), 1);
        assert_eq!(not_array[0].index, None);
        assert!(match &not_array[0].reason {
            DecodeError::EntriesNotArray => true,
            DecodeError::NotJson(_)
            | DecodeError::MissingEntries
            | DecodeError::BadEntry(_)
            | DecodeError::BadMessage(_) => false,
        });
    }

    #[test]
    fn decode_message_decodes_valid_report_and_rejects_malformed() {
        let report = arrival("a").report;
        let bytes = serde_json::to_vec(&report).unwrap();
        assert_eq!(decode_message(&bytes).unwrap(), report);
        assert!(match decode_message(b"not json").unwrap_err() {
            DecodeError::NotJson(_) => true,
            DecodeError::MissingEntries
            | DecodeError::EntriesNotArray
            | DecodeError::BadEntry(_)
            | DecodeError::BadMessage(_) => false,
        });
        assert!(match decode_message(br#"{"worker":"A"}"#).unwrap_err() {
            DecodeError::BadMessage(_) => true,
            DecodeError::NotJson(_)
            | DecodeError::MissingEntries
            | DecodeError::EntriesNotArray
            | DecodeError::BadEntry(_) => false,
        });
    }

    #[test]
    fn inbox_message_with_malformed_sender_is_rejected() {
        let message =
            br#"{"worker":"bad id!","at":"2026-01-01T00:00:00Z","status":"done","text":"hi"}"#;
        assert!(match decode_message(message).unwrap_err() {
            DecodeError::BadMessage(_) => true,
            DecodeError::NotJson(_)
            | DecodeError::MissingEntries
            | DecodeError::EntriesNotArray
            | DecodeError::BadEntry(_) => false,
        });
    }

    #[test]
    fn inbox_message_at_is_utc_with_z_and_nanos_or_rejected() {
        let message = br#"{"worker":"A","at":"2026-01-01T01:00:00.123456789+01:00","status":"done","text":"hi"}"#;
        let value = serde_json::to_value(decode_message(message).unwrap()).unwrap();
        assert_eq!(value["at"], "2026-01-01T00:00:00.123456789Z");
        let message = br#"{"worker":"A","at":"t1","status":"done","text":"hi"}"#;
        assert!(match decode_message(message).unwrap_err() {
            DecodeError::BadMessage(_) => true,
            DecodeError::NotJson(_)
            | DecodeError::MissingEntries
            | DecodeError::EntriesNotArray
            | DecodeError::BadEntry(_) => false,
        });
    }
}
