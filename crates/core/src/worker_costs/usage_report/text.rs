use super::cache_saving::saving_rates;
use super::cache_text::sections;
use super::chart::{bars_svg, daily_svg, pad_days, Heading};
use super::{
    admits, daily, group_by, harness_report, parse, priced, weekday, Dim, Entry, Filter, Group,
    Ledger, Report, Role, NO_DATA, NO_PRICE,
};
use crate::chat_process::UsageLine;
use crate::wire::view::Pricing;
use crate::worker::TicketKeys;
use crate::worker_costs::tickets::{parse_windows, WorkerWindow};
use crate::worker_costs::{builtin_prices, count, Usd, NO_USAGE};
use chrono::TimeZone;
use std::collections::BTreeSet;
use std::path::PathBuf;

const LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
const UNPRICED_MARK: char = '?';
const GAP_MARK: char = ' ';
const GAP: &str = "  ";
const SPARKLINE_LEGEND: &str = "? = day with rows but no price";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Daily,
    By(Dim),
    Cache,
}

pub struct Inputs<'a> {
    pub usage: &'a str,
    pub workers: &'a str,
    pub tickets: &'a TicketKeys,
}

fn dollars(group: &Group) -> f64 {
    group.est.known.unwrap_or(0.0)
}

pub fn sparkline(days: &[Group]) -> String {
    let peak = days.iter().map(dollars).fold(0.0, f64::max);
    days.iter()
        .map(|day| match day.state() {
            Some(NO_DATA) => GAP_MARK,
            Some(_) => UNPRICED_MARK,
            None if peak > 0.0 => LEVELS[(dollars(day) / peak * 7.0).round() as usize],
            None => LEVELS[0],
        })
        .collect()
}

fn dim_name(dim: Dim) -> &'static str {
    match dim {
        Dim::Kind => "kind",
        Dim::Store => "store",
        Dim::Harness => "harness",
        Dim::Model => "model",
        Dim::Ticket => "ticket",
        Dim::Run => "run",
        Dim::Thread => "thread",
        Dim::SendIt => "send-it",
    }
}

fn width(texts: impl Iterator<Item = String>) -> usize {
    texts.map(|text| text.chars().count()).max().unwrap_or(0)
}

fn columns(groups: &[&Group], extra: impl Fn(&Group) -> String) -> Vec<String> {
    let rows: Vec<&&Group> = groups
        .iter()
        .filter(|group| group.state().is_none())
        .collect();
    let key_width = width(rows.iter().map(|group| group.key.clone()));
    let cost_width = width(rows.iter().map(|group| group.cost_label()));
    groups
        .iter()
        .map(|group| match group.state() {
            None => format!(
                "{:<key_width$}{GAP}{:<cost_width$}{GAP}{}",
                group.key,
                group.cost_label(),
                extra(group)
            ),
            Some(NO_PRICE) => format!("{}{GAP}{}", group.line(), extra(group)),
            Some(_) => group.line(),
        })
        .collect()
}

pub(super) fn tokens(group: &Group) -> String {
    let tokens = group.tokens;
    format!(
        "in {}{GAP}out {}{GAP}read {}{GAP}write {}",
        count(tokens.input),
        count(tokens.output),
        count(tokens.cache_read),
        count(tokens.cache_write)
    )
}

fn page(title: String, body: Vec<String>, malformed: usize) -> String {
    let mut lines = vec![title];
    lines.extend(body);
    if malformed > 0 {
        lines.push(format!("malformed lines skipped: {malformed}"));
    }
    lines.join("\n")
}

fn table_body(report: &Report, extra: impl Fn(&Group) -> String) -> Vec<String> {
    if report.groups.is_empty() {
        return vec![NO_USAGE.to_string()];
    }
    let all: Vec<&Group> = report.groups.iter().chain([&report.total]).collect();
    columns(&all, extra)
}

fn table(report: &Report, title: String, extra: impl Fn(&Group) -> String) -> String {
    page(title, table_body(report, extra), report.malformed)
}

fn daily_text(report: &Report) -> String {
    let title = "usage daily (local days)".to_string();
    if report.groups.is_empty() {
        return table(report, title, tokens);
    }
    let days = pad_days(&report.groups);
    let dated: Vec<Group> = days
        .iter()
        .filter(|day| day.metered > 0)
        .map(|day| Group {
            key: weekday(&day.key)
                .map_or_else(|| day.key.clone(), |name| format!("{} {name}", day.key)),
            ..day.clone()
        })
        .collect();
    let used: Vec<&Group> = dated.iter().chain([&report.total]).collect();
    let trend = sparkline(&days);
    let mut body = vec![format!("trend{GAP}{trend}")];
    if trend.contains(UNPRICED_MARK) {
        body.push(SPARKLINE_LEGEND.to_string());
    }
    body.extend(columns(&used, tokens));
    page(title, body, report.malformed)
}

fn cache(group: &Group) -> String {
    let tokens = group.tokens;
    format!(
        "hit {}{GAP}read {}{GAP}write {}{GAP}input {}",
        group
            .cache_hit_rate()
            .map_or_else(|| "–".to_string(), |rate| format!("{:.0}%", rate * 100.0)),
        count(tokens.cache_read),
        count(tokens.cache_write),
        count(tokens.input)
    )
}

fn ledger_of(inputs: &Inputs) -> (Vec<WorkerWindow>, Ledger) {
    let windows = parse_windows(inputs.workers);
    let ledger = parse(inputs.usage, &windows, inputs.tickets);
    (windows, ledger)
}

fn report_of<Tz: TimeZone>(
    view: View,
    scope: (&Ledger, &[WorkerWindow]),
    filter: &Filter,
    zone: &Tz,
    pricing: &Pricing,
) -> Report {
    let (ledger, windows) = scope;
    match view {
        View::Daily => daily(ledger, windows, filter, zone, pricing),
        View::By(Dim::Harness) => harness_report(ledger, windows, filter, pricing),
        View::By(dim) => group_by(dim, ledger, windows, filter, pricing),
        View::Cache => group_by(Dim::Model, ledger, windows, filter, pricing),
    }
}

fn cache_text(
    report: &Report,
    scope: (&Ledger, &[WorkerWindow]),
    filter: &Filter,
    pricing: &Pricing,
) -> String {
    let (ledger, windows) = scope;
    let admitted: Vec<Entry> = ledger
        .entries
        .iter()
        .filter(|entry| entry.role == Role::Main && admits(entry, filter, windows))
        .cloned()
        .collect();
    let prices = builtin_prices(pricing.provider);
    let mut body = table_body(report, cache);
    let price = |line: &UsageLine| priced(line, pricing, &prices).unwrap_or_else(|| Usd::of(None));
    body.extend(sections(&admitted, &price, |model| {
        saving_rates(model, pricing, &prices)
    }));
    page("usage cache by model".to_string(), body, report.malformed)
}

pub fn render<Tz: TimeZone>(
    view: View,
    inputs: &Inputs,
    filter: &Filter,
    zone: &Tz,
    pricing: &Pricing,
) -> String {
    let (windows, ledger) = ledger_of(inputs);
    let scope = (&ledger, windows.as_slice());
    let report = report_of(view, scope, filter, zone, pricing);
    match view {
        View::Daily => daily_text(&report),
        View::By(dim) => table(&report, format!("usage by {}", dim_name(dim)), tokens),
        View::Cache => cache_text(&report, scope, filter, pricing),
    }
}

pub fn chart<Tz: TimeZone>(
    view: View,
    inputs: &Inputs,
    filter: &Filter,
    zone: &Tz,
    pricing: &Pricing,
) -> Option<String> {
    let (windows, ledger) = ledger_of(inputs);
    let report = report_of(view, (&ledger, &windows), filter, zone, pricing);
    let mut subtitle = tokens(&report.total);
    if report.malformed > 0 {
        subtitle.push_str(&format!("  malformed lines skipped: {}", report.malformed));
    }
    match view {
        View::Daily => Some(daily_svg(
            &report.groups,
            &Heading {
                title: "Daily spend",
                subtitle: &subtitle,
            },
        )),
        View::By(dim) => Some(bars_svg(
            &report.groups,
            &Heading {
                title: &format!("Spend by {}", dim_name(dim)),
                subtitle: &subtitle,
            },
        )),
        View::Cache => None,
    }
}

pub fn stores_to_read(usage: &str, only: Option<&str>) -> Vec<String> {
    if let Some(only) = only {
        return vec![only.to_string()];
    }
    parse(usage, &[], &TicketKeys::default())
        .entries
        .into_iter()
        .filter_map(|entry| entry.line.store)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    Text,
    Png(PathBuf),
    Inline,
}

pub fn choose(
    view: View,
    text: bool,
    png: Option<PathBuf>,
    inline: impl FnOnce() -> bool,
) -> Result<Output, &'static str> {
    let has_chart = view != View::Cache;
    match png {
        Some(_) if !has_chart => Err("the cache view has no chart"),
        Some(path) => Ok(Output::Png(path)),
        None if text || !has_chart => Ok(Output::Text),
        None if inline() => Ok(Output::Inline),
        None => Ok(Output::Text),
    }
}

#[cfg(test)]
mod tests;
