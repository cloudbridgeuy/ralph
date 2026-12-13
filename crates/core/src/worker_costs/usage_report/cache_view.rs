use super::cache_periods::main_runs;
use super::{Entry, Role};
use crate::chat_process::{processes, ResetReason, UsageLine};
use crate::worker_costs::Usd;
use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessStart {
    Reset(ResetReason),
    NewRun,
    Cut,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProcessCost {
    pub cost: Usd,
    pub turns: u64,
    pub start: ProcessStart,
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProcessSummary {
    pub processes: usize,
    pub total: Usd,
    pub mean: Option<f64>,
    pub median: Option<f64>,
    pub median_turns: Option<u64>,
    pub by_start: Vec<(String, usize, Usd)>,
}

pub fn runless_rows(entries: &[Entry]) -> usize {
    entries
        .iter()
        .filter(|entry| entry.role == Role::Main)
        .filter(|entry| matches!(entry.line.kind.as_str(), "turn" | "ping"))
        .filter(|entry| entry.line.run.is_none())
        .count()
}

pub fn process_costs(entries: &[Entry], price: &dyn Fn(&UsageLine) -> Usd) -> Vec<ProcessCost> {
    main_runs(entries)
        .values()
        .flat_map(|rows| {
            let lines: Vec<UsageLine> = rows.iter().map(|row| row.line.clone()).collect();
            processes(&lines)
                .into_iter()
                .map(|rows| process_cost(rows, price))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn process_cost(rows: &[UsageLine], price: &dyn Fn(&UsageLine) -> Usd) -> ProcessCost {
    let start = match rows.first() {
        Some(first) if first.kind == "turn" && first.process_turn == Some(1) => first
            .reset
            .map_or(ProcessStart::NewRun, ProcessStart::Reset),
        _ => ProcessStart::Cut,
    };
    ProcessCost {
        cost: rows.iter().map(price).fold(Usd::default(), Usd::plus),
        turns: rows.iter().filter(|row| row.kind == "turn").count() as u64,
        start,
        complete: start != ProcessStart::Cut,
    }
}

fn sorted<T: PartialOrd + Copy>(values: impl Iterator<Item = T>) -> Vec<T> {
    let mut values: Vec<T> = values.collect();
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    values
}

pub(super) fn median(costs: &[f64]) -> Option<f64> {
    let middle = costs.len() / 2;
    match costs.len() {
        0 => None,
        len if len % 2 == 1 => costs.get(middle).copied(),
        _ => Some((costs.get(middle.checked_sub(1)?)? + costs.get(middle)?) / 2.0),
    }
}

fn median_lower(values: &[u64]) -> Option<u64> {
    values.get(values.len().checked_sub(1)? / 2).copied()
}

pub fn summarize(costs: &[ProcessCost]) -> ProcessSummary {
    let ordered = sorted(
        costs
            .iter()
            .filter(|cost| !cost.cost.missing)
            .filter_map(|cost| cost.cost.known),
    );
    let complete: Vec<&ProcessCost> = costs.iter().filter(|cost| cost.complete).collect();
    let mut turns: Vec<u64> = complete.iter().map(|cost| cost.turns).collect();
    turns.sort_unstable();
    ProcessSummary {
        processes: costs.len(),
        total: costs
            .iter()
            .map(|cost| cost.cost)
            .fold(Usd::default(), Usd::plus),
        mean: (!ordered.is_empty()).then(|| ordered.iter().sum::<f64>() / ordered.len() as f64),
        median: median(&ordered),
        median_turns: median_lower(&turns),
        by_start: START_ORDER
            .iter()
            .filter_map(|(label, start)| {
                let group: Vec<&&ProcessCost> = complete
                    .iter()
                    .filter(|cost| cost.start == *start)
                    .collect();
                (!group.is_empty()).then(|| {
                    (
                        label.to_string(),
                        group.len(),
                        group
                            .iter()
                            .map(|cost| cost.cost)
                            .fold(Usd::default(), Usd::plus),
                    )
                })
            })
            .collect(),
    }
}

pub(super) const START_ORDER: [(&str, ProcessStart); 4] = [
    ("tokens", ProcessStart::Reset(ResetReason::Tokens)),
    ("turns", ProcessStart::Reset(ResetReason::Turns)),
    ("restart", ProcessStart::Reset(ResetReason::Restart)),
    ("new run", ProcessStart::NewRun),
];

#[cfg(test)]
#[path = "cache_view_tests.rs"]
mod cache_view_tests;
