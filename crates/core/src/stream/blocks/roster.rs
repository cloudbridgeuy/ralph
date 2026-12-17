use serde::{Deserialize, Serialize};
use std::fmt;

use super::worker_view::{bounded_id, parse_id, preview, Preview};
use crate::chat_status::WorkerActivity;
use crate::worker::{branch_name, HarnessId, ReportKind, WorkerId};
use crate::workers_view::RowState;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct PendingIds(String);

impl TryFrom<String> for PendingIds {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() > 256
            || value.split(',').any(|part| {
                part.is_empty() || part.chars().any(|c| c.is_whitespace() || c.is_control())
            })
        {
            return Err("invalid requests");
        }
        Ok(Self(value))
    }
}

impl fmt::Display for PendingIds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RosterRow {
    #[serde(deserialize_with = "bounded_id")]
    pub id: WorkerId,
    pub harness: HarnessId,
    pub state: Option<RowState>,
    pub requests: Option<PendingIds>,
    pub report: Preview,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RosterData")]
pub struct Roster {
    rows: Vec<RosterRow>,
    omitted: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RosterData {
    rows: Vec<RosterRow>,
    omitted: usize,
}

impl TryFrom<RosterData> for Roster {
    type Error = &'static str;
    fn try_from(value: RosterData) -> Result<Self, Self::Error> {
        if value.rows.len() > 3
            || (value.omitted > 0 && value.rows.len() != 3)
            || value.rows.len().checked_add(value.omitted).is_none()
        {
            return Err("invalid roster count");
        }
        Ok(Self {
            rows: value.rows,
            omitted: value.omitted,
        })
    }
}

impl Roster {
    pub fn rows(&self) -> &[RosterRow] {
        &self.rows
    }
    pub fn omitted(&self) -> usize {
        self.omitted
    }
}

fn state(raw: &str) -> Option<Option<RowState>> {
    let activity = match raw {
        "-" => return Some(None),
        "gone" => return Some(Some(RowState::Gone)),
        "permission" => WorkerActivity::Permission,
        "busy" => WorkerActivity::Busy,
        "idle" => WorkerActivity::Idle,
        "running" => WorkerActivity::Running,
        other => WorkerActivity::Reported(ReportKind::parse(other)?),
    };
    Some(Some(RowState::Live(activity)))
}

fn row(line: &str) -> Option<RosterRow> {
    if line.chars().any(char::is_control) {
        return None;
    }
    let mut parts = line.splitn(5, ' ');
    let id = parse_id(parts.next()?)?;
    let harness_raw = parts.next()?;
    let harness = HarnessId::ALL
        .into_iter()
        .find(|h| h.as_str() == harness_raw)?;
    let state = state(parts.next()?)?;
    let fourth = parts.next()?;
    let tail = parts.next()?;
    let (requests, branch, report) = if let Some(requests) = fourth.strip_prefix("requests=") {
        let (branch, report) = tail.split_once(' ')?;
        (
            Some(PendingIds::try_from(requests.to_string()).ok()?),
            branch,
            report,
        )
    } else {
        (None, fourth, tail)
    };
    let report = match branch {
        "in-place" | "unknown" => format!("{branch} · {report}"),
        _ if branch == branch_name(id.as_str()) => report.to_string(),
        _ => return None,
    };
    Some(RosterRow {
        id,
        harness,
        state,
        requests,
        report: preview(report).ok()?,
    })
}

pub fn parse_roster(text: &str) -> Option<Roster> {
    if text == "no workers" {
        return Some(Roster {
            rows: Vec::new(),
            omitted: 0,
        });
    }
    if text.is_empty() {
        return None;
    }
    let mut rows = Vec::new();
    let mut omitted: usize = 0;
    for line in text.split('\n') {
        let row = row(line)?;
        if rows.len() < 3 {
            rows.push(row);
        } else {
            omitted = omitted.checked_add(1)?;
        }
    }
    Some(Roster { rows, omitted })
}

#[cfg(test)]
mod tests;
