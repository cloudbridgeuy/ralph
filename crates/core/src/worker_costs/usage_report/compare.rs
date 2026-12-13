use super::cache_view::median;
use super::{admits, builtin_prices, chat_harness, partition, priced, Entry, Filter, Ledger, Role};
use crate::chat_process::{processes, UsageLine};
use crate::wire::price::PriceTable;
use crate::wire::view::Pricing;
use crate::worker_costs::NO_USAGE;
use std::collections::BTreeMap;
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Cold,
    Warm,
    Unknown,
}

impl Phase {
    fn of(line: &UsageLine) -> Self {
        match line.process_turn {
            Some(1) => Self::Cold,
            Some(n) if n > 1 => Self::Warm,
            _ => Self::Unknown,
        }
    }
}

struct Estimate(f64);

struct Turn<'a> {
    entry: &'a Entry,
    phase: Phase,
    usd: Option<Estimate>,
}

impl<'a> Turn<'a> {
    fn new(entry: &'a Entry, pricing: &Pricing, table: &PriceTable) -> Self {
        let usd = priced(&entry.line, pricing, table)
            .filter(|cost| !cost.missing)
            .and_then(|cost| cost.known)
            .filter(|cost| cost.is_finite() && *cost >= 0.0)
            .map(Estimate);
        Self {
            entry,
            phase: Phase::of(&entry.line),
            usd,
        }
    }
}

#[derive(Default)]
struct Harness<'a> {
    turns: Vec<Turn<'a>>,
    processes: Vec<Range<usize>>,
}

fn intact(entries: &[&Entry]) -> bool {
    entries
        .first()
        .is_some_and(|entry| entry.line.run.as_deref().is_some_and(|run| !run.is_empty()))
        && entries.iter().enumerate().all(|(index, entry)| {
            u64::try_from(index).ok().and_then(|n| n.checked_add(1)) == entry.line.process_turn
        })
}

fn samples<'a>(
    ledger: &'a Ledger,
    filter: &Filter,
    pricing: &Pricing,
) -> BTreeMap<String, Harness<'a>> {
    let mut filter = filter.clone();
    if filter.kind.is_none() {
        filter.kind = Some("main".to_string());
    }
    let table = builtin_prices(pricing.provider);
    let entries = ledger
        .entries
        .iter()
        .filter(|entry| entry.role == Role::Main && entry.line.kind == "turn");
    let partitions = partition(entries, |entry| {
        (
            entry.line.store.clone(),
            entry.line.run.clone(),
            chat_harness(entry.line.harness.as_deref()).to_string(),
        )
    });
    let mut result: BTreeMap<String, Harness<'_>> = BTreeMap::new();
    for ((_, _, harness), entries) in partitions {
        let lines: Vec<_> = entries.iter().map(|entry| entry.line.clone()).collect();
        let mut offset = 0;
        for segment in processes(&lines) {
            let rows = &entries[offset..offset + segment.len()];
            offset += segment.len();
            let chosen: Vec<_> = rows
                .iter()
                .filter(|entry| admits(entry, &filter, &[]))
                .map(|entry| Turn::new(entry, pricing, &table))
                .collect();
            if chosen.is_empty() {
                continue;
            }
            let complete = chosen.len() == rows.len() && intact(rows);
            let group = result.entry(harness.clone()).or_default();
            let start = group.turns.len();
            group.turns.extend(chosen);
            if complete {
                group.processes.push(start..group.turns.len());
            }
        }
    }
    result
}

#[derive(Clone, Copy)]
enum Metric {
    Tokens(&'static str),
    Read,
    Usd,
    UsdPerTurn,
}

impl Metric {
    fn label(self) -> &'static str {
        match self {
            Self::Tokens(name) => name,
            Self::Read => "read %",
            Self::Usd => "estimated USD",
            Self::UsdPerTurn => "estimated USD per turn",
        }
    }
}

struct Metrics([Option<f64>; 7]);

fn values(turns: &[&Turn<'_>]) -> Metrics {
    let n = turns.len() as f64;
    let sum = |tokens: fn(&UsageLine) -> u64| {
        turns
            .iter()
            .map(|turn| tokens(&turn.entry.line) as f64)
            .sum::<f64>()
    };
    let input = sum(|line| line.input_tokens);
    let writes = sum(|line| line.cache_creation_input_tokens);
    let read = sum(|line| line.cache_read_input_tokens);
    let output = sum(|line| line.output_tokens);
    let thought = turns.iter().try_fold(0.0, |sum, turn| {
        let line = &turn.entry.line;
        line.reasoning_tokens
            .filter(|value| *value <= line.output_tokens)
            .map(|value| sum + value as f64)
    });
    let usd = turns.iter().try_fold(0.0, |sum, turn| {
        turn.usd.as_ref().map(|value| sum + value.0)
    });
    let prompt = input + writes + read;
    Metrics([
        Some(input),
        Some(writes),
        (prompt > 0.0).then_some(100.0 * read / prompt),
        Some(output),
        thought,
        usd,
        usd.map(|value| value / n),
    ])
}

struct Stats {
    count: usize,
    mean: f64,
    median: f64,
}

fn summarize(values: impl Iterator<Item = Option<f64>>) -> Option<Stats> {
    let mut values: Vec<f64> = values.flatten().collect();
    values.sort_by(f64::total_cmp);
    Some(Stats {
        count: values.len(),
        mean: values.iter().sum::<f64>() / values.len() as f64,
        median: median(&values)?,
    })
}

fn metric(
    label: &str,
    values: impl Iterator<Item = Option<f64>>,
    total: usize,
    money: bool,
) -> String {
    if let Some(Stats {
        count,
        mean,
        median,
    }) = summarize(values)
    {
        let precision = if money { 8 } else { 2 };
        format!("{label}: {count}/{total} mean {mean:.precision$} median {median:.precision$}")
    } else {
        format!("{label}: 0/{total} –")
    }
}

fn render_phase(out: &mut Vec<String>, name: &str, group: &Harness<'_>, phase: Option<Phase>) {
    let matches = |turn: &&Turn<'_>| phase.is_none_or(|phase| turn.phase == phase);
    let turns: Vec<_> = group.turns.iter().filter(matches).collect();
    let process_values: Vec<_> = group
        .processes
        .iter()
        .map(|range| {
            group.turns[range.clone()]
                .iter()
                .filter(matches)
                .collect::<Vec<_>>()
        })
        .filter(|process| !process.is_empty())
        .map(|process| values(&process))
        .collect();
    let turn_values: Vec<_> = turns.iter().map(|turn| values(&[*turn])).collect();
    let metrics = [
        Metric::Tokens("input"),
        Metric::Tokens("writes"),
        Metric::Read,
        Metric::Tokens("output"),
        Metric::Tokens("thinking"),
        Metric::Usd,
        Metric::UsdPerTurn,
    ];
    for (kind, rows) in [("turn", &turn_values), ("process", &process_values)] {
        for (index, measure) in metrics.iter().enumerate() {
            if kind == "turn" && matches!(measure, Metric::UsdPerTurn) {
                continue;
            }
            out.push(metric(
                &format!("{name} {kind} {}", measure.label()),
                rows.iter().map(|row| row.0[index]),
                rows.len(),
                matches!(measure, Metric::Usd | Metric::UsdPerTurn),
            ));
        }
    }
    out.push(format!(
        "{name} no price: {} turns",
        turns.iter().filter(|turn| turn.usd.is_none()).count()
    ));
}

pub fn compare(ledger: &Ledger, filter: &Filter, pricing: &Pricing) -> String {
    let groups = samples(ledger, filter, pricing);
    let mut out = vec![
        "usage compare".to_string(),
        "n/N = valid/selected samples; input, writes, output and thinking in tokens".to_string(),
    ];
    if groups.is_empty() {
        out.push(NO_USAGE.to_string());
    }
    for (name, group) in groups {
        out.push(format!("harness: {name}"));
        let mut models: BTreeMap<&str, usize> = BTreeMap::new();
        for turn in &group.turns {
            let model = turn
                .entry
                .line
                .model
                .as_deref()
                .filter(|model| !model.trim().is_empty())
                .unwrap_or("(model missing)");
            *models.entry(model).or_default() += 1;
        }
        for (model, count) in models {
            out.push(format!("model {model}: {count} turns"));
        }
        let omitted = group.turns.len() - group.processes.iter().map(Range::len).sum::<usize>();
        out.push(format!("turns omitted from process statistics: {omitted}"));
        for (phase, selected) in [
            ("cold", Some(Phase::Cold)),
            ("warm", Some(Phase::Warm)),
            ("unknown", Some(Phase::Unknown)),
            ("all", None),
        ] {
            if selected == Some(Phase::Unknown)
                && !group.turns.iter().any(|turn| turn.phase == Phase::Unknown)
            {
                continue;
            }
            render_phase(&mut out, phase, &group, selected);
        }
    }
    if ledger.malformed > 0 {
        out.push(format!("malformed lines skipped: {}", ledger.malformed));
    }
    out.join("\n")
}

#[cfg(test)]
mod tests;
