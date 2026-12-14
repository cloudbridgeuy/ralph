use crate::chat_memory::{Entry, Role};
use crate::chat_status::Listed;
use crate::inbox::age;
use crate::workers_view::cut;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

const MARKUP: &[char] = &['*', '_', '-', '>', '#', ' '];

pub struct RecapFacts<'a> {
    pub entries: &'a [Entry],
    pub now: DateTime<Utc>,
    pub workers: usize,
    pub unpushed: usize,
    pub width: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecapData {
    pub last_at: String,
    pub asked: Option<String>,
    pub next: Option<String>,
    pub workers: usize,
    pub unpushed: usize,
}

pub fn live_count(listed: &[Listed]) -> usize {
    listed.iter().filter(|entry| entry.is_live()).count()
}

pub fn extract_recap(entries: &[Entry], workers: usize, unpushed: usize) -> Option<RecapData> {
    let readable = || entries.iter().rev().filter(|entry| !entry.is_corrupt());
    let (last, reply) = (
        readable().next()?,
        readable().find(|entry| entry.role == Role::Assistant)?,
    );
    let asked = readable()
        .find(|entry| entry.role == Role::User)
        .and_then(|entry| {
            entry
                .text
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
        })
        .map(str::to_string);
    Some(RecapData {
        last_at: last.at.clone(),
        asked,
        next: next_step(&reply.text).map(str::to_string),
        workers,
        unpushed,
    })
}

pub fn render_recap(data: &RecapData, now: DateTime<Utc>, width: usize) -> Vec<String> {
    [
        Some(format!("last session · {} ago", age(&data.last_at, now))),
        data.asked.as_deref().map(|line| format!("  you: {line}")),
        data.next.as_deref().map(|text| format!("  next: {text}")),
        live_line(data.workers, data.unpushed),
    ]
    .into_iter()
    .flatten()
    .map(|line| cut(&line, width))
    .collect()
}

pub fn recap(facts: &RecapFacts) -> Vec<String> {
    extract_recap(facts.entries, facts.workers, facts.unpushed)
        .map_or_else(Vec::new, |data| render_recap(&data, facts.now, facts.width))
}

fn live_line(workers: usize, unpushed: usize) -> Option<String> {
    let noun = if workers == 1 { "worker" } else { "workers" };
    let parts: Vec<String> = [
        (workers > 0).then(|| format!("{workers} {noun}")),
        (unpushed > 0).then(|| format!("{unpushed} unpushed")),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| format!("  live: {}", parts.join(" · ")))
}

pub fn next_step(reply: &str) -> Option<&str> {
    reply.lines().rev().find_map(next_text)
}

fn next_text(line: &str) -> Option<&str> {
    let line = line.trim_start_matches(MARKUP);
    let rest = strip_word(line, "next")?;
    let rest = strip_word(rest, " step").unwrap_or(rest);
    let text = rest
        .trim_start_matches(MARKUP)
        .strip_prefix(':')?
        .trim_matches(MARKUP);
    (!text.is_empty()).then_some(text)
}

fn strip_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let head = text.get(..word.len())?;
    head.eq_ignore_ascii_case(word)
        .then(|| text.get(word.len()..))
        .flatten()
}

#[cfg(test)]
mod tests;
