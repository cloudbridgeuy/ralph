use crate::inbox::{age, DecodeError, Entry, InboxId, Position, Skipped};
use crate::worker::Report;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::fmt;
use std::num::NonZeroUsize;
use std::str::FromStr;

pub const RECENT_LEFT: usize = 50;
pub const DISMISS_REASON_CHARS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DismissReason(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadReason {
    Blank,
    MultiLine,
    TooLong,
}

impl fmt::Display for BadReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Blank => f.write_str("dismiss needs a short reason."),
            Self::MultiLine => f.write_str("the dismiss reason must be one line."),
            Self::TooLong => write!(
                f,
                "the dismiss reason must be at most {DISMISS_REASON_CHARS} characters."
            ),
        }
    }
}

impl FromStr for DismissReason {
    type Err = BadReason;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let reason = raw.trim();
        match reason {
            "" => Err(BadReason::Blank),
            _ if reason.contains(['\n', '\r']) => Err(BadReason::MultiLine),
            _ if reason.chars().count() > DISMISS_REASON_CHARS => Err(BadReason::TooLong),
            _ => Ok(Self(reason.to_string())),
        }
    }
}

impl TryFrom<String> for DismissReason {
    type Error = BadReason;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        raw.parse()
    }
}

impl From<DismissReason> for String {
    fn from(reason: DismissReason) -> Self {
        reason.0
    }
}

impl fmt::Display for DismissReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Fate {
    Sent,
    SendIt,
    Dropped,
    Dismissed(DismissReason),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Retired {
    pub id: InboxId,
    pub fate: Fate,
    pub left_at: DateTime<Utc>,
    pub report: Report,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State<'a> {
    Unread(Position),
    Left(&'a Fate),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row<'a> {
    pub id: InboxId,
    pub state: State<'a>,
    pub report: &'a Report,
}

impl fmt::Display for State<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unread(_) => "unread",
            Self::Left(Fate::Sent) => "sent",
            Self::Left(Fate::SendIt) => "send-it",
            Self::Left(Fate::Dropped) => "dropped",
            Self::Left(Fate::Dismissed(_)) => "dismissed",
        })
    }
}

pub fn decode(bytes: &[u8]) -> (Vec<Retired>, Vec<Skipped>) {
    let mut rows = Vec::new();
    let mut skipped = Vec::new();
    let lines = bytes.split(|byte| *byte == b'\n').enumerate();
    for (index, line) in lines.filter(|(_, line)| !line.is_empty()) {
        match serde_json::from_slice(line) {
            Ok(row) => rows.push(row),
            Err(error) => skipped.push(Skipped {
                index: Some(index),
                source: None,
                reason: DecodeError::BadEntry(error),
            }),
        }
    }
    (rows, skipped)
}

pub fn recent<'a>(queued: &'a [Entry], left: &'a [Retired]) -> Vec<Row<'a>> {
    let mut seen = BTreeSet::new();
    let still_queued = |gone: &Retired| {
        queued
            .iter()
            .any(|entry| entry.id == gone.id && entry.report == gone.report)
    };
    let gone = left
        .iter()
        .rev()
        .filter(|gone| !still_queued(gone) && seen.insert(gone.id))
        .take(RECENT_LEFT)
        .map(|gone| Row {
            id: gone.id,
            state: State::Left(&gone.fate),
            report: &gone.report,
        });
    let unread = queued.iter().enumerate().map(|(index, entry)| Row {
        id: entry.id,
        state: State::Unread(Position(NonZeroUsize::MIN.saturating_add(index))),
        report: &entry.report,
    });
    let mut rows: Vec<Row> = gone.chain(unread).collect();
    rows.sort_by_key(|row| Reverse((row.report.at, row.id)));
    rows
}

pub fn table(rows: &[Row], now: DateTime<Utc>) -> String {
    if rows.is_empty() {
        return "No reports.".to_string();
    }
    let cells: Vec<[String; 7]> = rows
        .iter()
        .map(|row| {
            [
                format!("id {}", row.id),
                match row.state {
                    State::Unread(position) => format!("#{position}"),
                    State::Left(_) => "-".to_string(),
                },
                row.report.from.to_string(),
                row.report.status.to_string(),
                row.state.to_string(),
                age(&row.report.at.to_rfc3339(), now),
                match row.state {
                    State::Left(Fate::Dismissed(reason)) => reason.to_string(),
                    State::Unread(_) | State::Left(_) => String::new(),
                },
            ]
        })
        .collect();
    let widths: [usize; 7] = std::array::from_fn(|column| {
        cells
            .iter()
            .map(|row| row[column].chars().count())
            .max()
            .unwrap_or(0)
    });
    cells
        .iter()
        .map(|row| {
            let padded: Vec<String> = row
                .iter()
                .zip(widths)
                .map(|(cell, width)| format!("{cell:<width$}"))
                .collect();
            padded.join("  ").trim_end().to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests;
