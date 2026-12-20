use crate::inbox::{age, DecodeError, Entry, InboxId, Position, Skipped};
use crate::worker::Report;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::fmt;
use std::num::NonZeroUsize;

pub const RECENT_LEFT: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Fate {
    Sent,
    SendIt,
    Dropped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Retired {
    pub id: InboxId,
    pub fate: Fate,
    pub left_at: DateTime<Utc>,
    pub report: Report,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Unread(Position),
    Left(Fate),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row<'a> {
    pub id: InboxId,
    pub state: State,
    pub report: &'a Report,
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unread(_) => "unread",
            Self::Left(Fate::Sent) => "sent",
            Self::Left(Fate::SendIt) => "send-it",
            Self::Left(Fate::Dropped) => "dropped",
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
            state: State::Left(gone.fate),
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
    let cells: Vec<[String; 6]> = rows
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
            ]
        })
        .collect();
    let widths: [usize; 6] = std::array::from_fn(|column| {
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
