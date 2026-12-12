use crate::ansi::{DIM, RESET};
use crate::chat_hold::HoldFilter;
use crate::chat_status::RunningWorker;
use crate::schedule_worker::source_matches_worker;
use crate::stream::ModelName;
use crate::worker::{ActivityState, HarnessId, WorkerId};
use serde::{Deserialize, Serialize};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const SEPARATOR: &str = " · ";
const ELLIPSIS: &str = "…";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoldProgress {
    pub id: WorkerId,
    pub harness: HarnessId,
    #[serde(default, deserialize_with = "crate::worker::lenient_model")]
    pub model: Option<ModelName>,
    pub activity: Option<ActivityState>,
    pub rebase: Option<(u32, u32)>,
    pub commits: Option<u32>,
}

fn elapsed_label(secs: u64) -> String {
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

fn plain_line(progress: &HoldProgress, elapsed_secs: u64, width: usize) -> String {
    let mut parts = vec![progress.id.to_string()];
    parts.extend(fixed_segments(progress, elapsed_secs));
    while parts.len() > 1 {
        let joined = parts.join(SEPARATOR);
        if joined.width() <= width {
            return joined;
        }
        parts.pop();
    }
    ellipsize(progress.id.as_str(), width)
        .unwrap_or_else(|| ELLIPSIS.repeat(usize::from(width > 0)))
}

fn styled(text: String, color: bool) -> String {
    if color && !text.is_empty() {
        format!("{DIM}{text}{RESET}")
    } else {
        text
    }
}

pub fn line(progress: &HoldProgress, elapsed_secs: u64, width: usize, color: bool) -> String {
    styled(plain_line(progress, elapsed_secs, width), color)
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

pub fn lines(progress: &[HoldProgress], elapsed_secs: u64, layout: Layout) -> Vec<String> {
    if layout.width == 0 || layout.slots == 0 {
        return Vec::new();
    }
    let count = if progress.len() <= layout.slots {
        progress.len()
    } else {
        layout.slots.saturating_sub(1)
    };
    let mut shown: Vec<String> = progress
        .iter()
        .take(count)
        .map(|item| line(item, elapsed_secs, layout.width, layout.color))
        .collect();
    let hidden = progress.len() - count;
    if hidden > 0 {
        shown.push(styled(
            truncate_to_width(&format!("+{hidden} more"), layout.width),
            layout.color,
        ));
    }
    shown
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
