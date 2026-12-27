use crate::ansi::{BOLD, DIM, RESET};
use crate::chat_hold::HoldFilter;
use crate::chat_status::RunningWorker;
use crate::inbox::age;
use crate::sanitize::strip_controls;
use crate::schedule_worker::source_matches_worker;
use crate::stream::ModelName;
use crate::worker::{ActivityState, HarnessId, StatusLine, WorkerId};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const SEPARATOR: &str = " · ";
const ELLIPSIS: &str = "…";
const STATUS_INDENT: &str = "  ";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoldProgress {
    pub id: WorkerId,
    pub harness: HarnessId,
    #[serde(default, deserialize_with = "crate::worker::lenient_model")]
    pub model: Option<ModelName>,
    pub activity: Option<ActivityState>,
    pub rebase: Option<(u32, u32)>,
    pub commits: Option<u32>,
    #[serde(default)]
    pub status: Option<HeldStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldStatus {
    pub at: String,
    pub text: String,
}

impl From<StatusLine> for HeldStatus {
    fn from(status: StatusLine) -> Self {
        Self {
            at: status.at,
            text: status.text,
        }
    }
}

pub fn elapsed_label(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m", secs / 60),
        _ => format!("{}h{:02}m", secs / 3600, secs % 3600 / 60),
    }
}

fn activity_word(state: ActivityState) -> &'static str {
    match state {
        ActivityState::Running | ActivityState::Background => "busy",
        ActivityState::Idle => "idle",
        ActivityState::Failed => "failed",
    }
}

fn commits_label(count: u32) -> String {
    let noun = if count == 1 { "commit" } else { "commits" };
    format!("{count} {noun}")
}

fn fixed_segments(progress: &HoldProgress, elapsed_secs: u64) -> Vec<String> {
    [
        Some(format!("held {}", elapsed_label(elapsed_secs))),
        progress
            .activity
            .map(|state| activity_word(state).to_string()),
        progress
            .rebase
            .map(|(done, total)| format!("rebase {done}/{total}")),
        progress.commits.map(commits_label),
        Some(progress.harness.as_str().to_string()),
        progress.model.as_ref().map(ToString::to_string),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn truncate_to_width(text: &str, width: usize) -> String {
    let mut used = 0;
    text.chars()
        .take_while(|c| {
            used += c.width().unwrap_or(0);
            used <= width
        })
        .collect()
}

fn ellipsize(text: &str, width: usize) -> Option<String> {
    if text.width() <= width {
        return Some(text.to_string());
    }
    let room = width.checked_sub(ELLIPSIS.width())?;
    let kept = truncate_to_width(text, room);
    (!kept.is_empty()).then(|| format!("{kept}{ELLIPSIS}"))
}

pub enum Role {
    Name,
    Detail,
    Update,
}

pub struct Segment {
    pub text: String,
    pub role: Role,
}

pub type Row = Vec<Segment>;

fn segment(text: String, role: Role) -> Segment {
    Segment { text, role }
}

fn header(progress: &HoldProgress, elapsed_secs: u64, width: usize) -> Row {
    let mut parts = vec![progress.id.to_string()];
    parts.extend(fixed_segments(progress, elapsed_secs));
    while parts.len() > 1 {
        let mut joined = parts.join(SEPARATOR);
        if joined.width() <= width {
            let detail = joined.split_off(parts[0].len());
            return vec![segment(joined, Role::Name), segment(detail, Role::Detail)];
        }
        parts.pop();
    }
    vec![segment(
        ellipsize(progress.id.as_str(), width)
            .unwrap_or_else(|| ELLIPSIS.repeat(usize::from(width > 0))),
        Role::Name,
    )]
}

fn render(row: Row, color: bool) -> String {
    row.into_iter()
        .map(|part| {
            let style = match part.role {
                Role::Name => BOLD,
                Role::Detail => DIM,
                Role::Update => "",
            };
            if color && !part.text.is_empty() && !style.is_empty() {
                format!("{style}{}{RESET}", part.text)
            } else {
                part.text
            }
        })
        .collect()
}

pub fn line(progress: &HoldProgress, elapsed_secs: u64, width: usize, color: bool) -> String {
    render(header(progress, elapsed_secs, width), color)
}

fn status_line(status: &HeldStatus, now: DateTime<Utc>, width: usize) -> Option<Row> {
    let text = strip_controls(&status.text).replace(['\n', '\t', '\r'], " ");
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let suffix = format!("{SEPARATOR}{} ago", age(&status.at, now));
    if let Some(text) = width
        .checked_sub(STATUS_INDENT.width() + suffix.width())
        .and_then(|room| ellipsize(text, room))
    {
        return Some(vec![
            segment(format!("{STATUS_INDENT}{text}"), Role::Update),
            segment(suffix, Role::Detail),
        ]);
    }
    let update = format!("{STATUS_INDENT}{text}");
    let clipped = ellipsize(&format!("{update}{suffix}"), width)?;
    if let Some(detail) = clipped.strip_prefix(&update) {
        Some(vec![
            segment(update, Role::Update),
            segment(detail.to_string(), Role::Detail),
        ])
    } else {
        Some(vec![segment(clipped, Role::Update)])
    }
}

fn block(progress: &HoldProgress, elapsed_secs: u64, layout: Layout) -> Vec<Row> {
    let status = progress
        .status
        .as_ref()
        .and_then(|status| status_line(status, layout.now, layout.width));
    std::iter::once(header(progress, elapsed_secs, layout.width))
        .chain(status)
        .collect()
}

pub fn rebase_progress(msgnum: &str, end: &str) -> Option<(u32, u32)> {
    let done = msgnum.trim().parse().ok()?;
    let total = end.trim().parse().ok().filter(|total| *total > 0)?;
    Some((done, total))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HoldState<'a> {
    Clear,
    Holding(Vec<&'a RunningWorker>),
}

pub fn hold_state<'a>(filter: &HoldFilter, running: &'a [RunningWorker]) -> HoldState<'a> {
    let sources = match filter {
        HoldFilter::Any => None,
        HoldFilter::Source(source) => Some(std::slice::from_ref(source)),
        HoldFilter::Set(sources) => Some(sources.as_slice()),
    };
    let held: Vec<&RunningWorker> = running
        .iter()
        .filter(|worker| worker.is_live())
        .filter(|worker| {
            sources.is_none_or(|sources| {
                sources
                    .iter()
                    .any(|source| source_matches_worker(source, worker.id.as_str()))
            })
        })
        .collect();
    if held.is_empty() {
        HoldState::Clear
    } else {
        HoldState::Holding(held)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub width: usize,
    pub slots: usize,
    pub color: bool,
    pub now: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dimensions {
    pub columns: usize,
    pub height: Option<std::num::NonZeroU16>,
}

impl Dimensions {
    pub fn slots(self) -> usize {
        self.height
            .map_or(4, |height| usize::from(height.get()).saturating_sub(1))
    }
}

pub fn rows(progress: &[HoldProgress], elapsed_secs: u64, layout: Layout) -> Vec<Row> {
    if layout.width == 0 || layout.slots == 0 {
        return Vec::new();
    }
    let blocks: Vec<Vec<Row>> = progress
        .iter()
        .map(|item| block(item, elapsed_secs, layout))
        .collect();
    let rows: usize = blocks.iter().map(Vec::len).sum();
    let budget = if rows <= layout.slots {
        layout.slots
    } else {
        layout.slots - 1
    };
    let mut shown = Vec::new();
    let mut count = 0;
    for block in blocks {
        if shown.len() + block.len() > budget {
            break;
        }
        shown.extend(block);
        count += 1;
    }
    let hidden = progress.len() - count;
    if hidden > 0 {
        shown.push(vec![segment(
            truncate_to_width(&format!("+{hidden} more"), layout.width),
            Role::Detail,
        )]);
    }
    shown
}

pub fn lines(progress: &[HoldProgress], elapsed_secs: u64, layout: Layout) -> Vec<String> {
    rows(progress, elapsed_secs, layout)
        .into_iter()
        .map(|row| render(row, layout.color))
        .collect()
}

pub fn redraw(
    lines: &[String],
    previous_widths: &[usize],
    bar: &str,
    bar_width: usize,
    dimensions: Dimensions,
) -> String {
    let columns = dimensions.columns.max(1);
    let rows: usize = previous_widths
        .iter()
        .map(|width| width.div_ceil(columns).max(1))
        .sum();
    let bar_rows = bar_width.div_ceil(columns).saturating_sub(1);
    let climb = rows.saturating_add(bar_rows);
    let climb = dimensions.height.map_or(climb, |height| {
        climb.min(usize::from(height.get()).saturating_sub(1))
    });
    let up = if climb == 0 {
        String::new()
    } else {
        format!("\x1b[{climb}A")
    };
    let above: String = lines.iter().map(|line| format!("{line}\n")).collect();
    format!("{up}\r\x1b[J{above}{}", bar.trim_end_matches('\n'))
}

#[cfg(test)]
mod tests;
