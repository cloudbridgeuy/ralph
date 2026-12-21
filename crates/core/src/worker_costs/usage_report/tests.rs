use super::*;
use crate::chat_process::UsageLine;
use crate::wire::price::PriceOverride;
use crate::wire::provider::{provider, ProviderId};
use crate::worker::TicketKeys;
use crate::worker_costs::tickets::parse_windows;
use crate::worker_costs::window::instant;
use chrono::FixedOffset;
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn jsonl(rows: &[Value]) -> String {
    rows.iter().map(|row| format!("{row}\n")).collect()
}

fn row(kind: &str, at: &str) -> Value {
    json!({
        "kind": kind, "at": at, "harness": "claude", "model": "claude-haiku-5-5",
        "input_tokens": 100, "output_tokens": 10,
        "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0,
    })
}

fn worker(id: &str, at: &str) -> Value {
    let mut value = row("worker", at);
    value["worker_id"] = json!(id);
    value["session_id"] = json!(id);
    value
}

fn with(mut value: Value, key: &str, field: Value) -> Value {
    value[key] = field;
    value
}

fn spawn(id: &str, at: &str, ticket: &str, harness: &str) -> Value {
    json!({"at": at, "worker_id": id, "event": "spawn", "ticket": ticket, "harness": harness})
}

fn linear_guz() -> TicketKeys {
    TicketKeys {
        linear: vec!["GUZ".into()],
        jira: Vec::new(),
    }
}

fn ledger(rows: &[Value], workers: &[Value], tickets: &TicketKeys) -> (Ledger, Vec<WorkerWindow>) {
    let windows = parse_windows(&jsonl(workers));
    (parse(&jsonl(rows), &windows, tickets), windows)
}

fn grouped(dim: Dim, rows: &[Value], workers: &[Value], filter: &Filter) -> Report {
    grouped_with(dim, rows, workers, filter, &TicketKeys::default())
}

fn grouped_with(
    dim: Dim,
    rows: &[Value],
    workers: &[Value],
    filter: &Filter,
    tickets: &TicketKeys,
) -> Report {
    let (ledger, windows) = ledger(rows, workers, tickets);
    let overrides: BTreeMap<String, PriceOverride> = BTreeMap::new();
    let provider = provider(ProviderId::Anthropic);
    let pricing = Pricing {
        provider: provider.as_ref(),
        overrides: &overrides,
    };
    group_by(dim, &ledger, &windows, filter, &pricing)
}

fn keys(report: &Report) -> Vec<&str> {
    report
        .groups
        .iter()
        .map(|group| group.key.as_str())
        .collect()
}

fn known(usd: Usd) -> Option<f64> {
    usd.known
}

#[test]
fn malformed_lines_are_counted_and_skipped() {
    let text = format!(
        "{}\nnot json\n{}\n{}\n\n{}\n",
        row("ask", "2026-11-05T10:00:00Z"),
        json!({"kind": "ask", "at": "yesterday"}),
        json!({"kind": "ask"}),
        row("mystery", "2026-11-05T10:00:00Z"),
    );
    let ledger = parse(&text, &[], &TicketKeys::default());
    assert_eq!((ledger.entries.len(), ledger.malformed), (1, 3));
}

#[test]
fn the_report_carries_the_malformed_count() {
    let report = grouped(
        Dim::Kind,
        &[row("ask", "2026-11-05T10:00:00Z"), json!({"kind": "ask"})],
        &[],
        &Filter::default(),
    );
    assert_eq!(report.malformed, 1);
}

#[test]
fn since_is_inclusive_and_until_is_exclusive() {
    let rows = [
        row("ask", "2026-11-05T10:00:00Z"),
        row("ask", "2026-11-05T11:00:00Z"),
        row("ask", "2026-11-05T12:00:00Z"),
    ];
    let filter = Filter {
        since: instant("2026-11-05T11:00:00Z"),
        until: instant("2026-11-05T12:00:00Z"),
        ..Filter::default()
    };
    let report = grouped(Dim::Kind, &rows, &[], &filter);
    assert_eq!(report.total.metered, 1);
}

#[test]
fn filters_narrow_by_store_harness_model_kind_and_ticket() {
    let at = "2026-11-05T10:00:00Z";
    let rows = [
        with(row("ask", at), "store", json!("a")),
        with(
            with(row("nap", at), "store", json!("b")),
            "model",
            json!("m2"),
        ),
        worker("w1", at),
        with(worker("w2", at), "harness", json!("codex")),
    ];
    let workers = [spawn("w1", "2026-11-05T09:00:00Z", "GUZ-1", "claude")];
    let count = |filter: Filter| grouped(Dim::Kind, &rows, &workers, &filter).total.metered;
    let by = |f: &dyn Fn(&mut Filter)| {
        let mut filter = Filter::default();
        f(&mut filter);
        count(filter)
    };
    assert_eq!(by(&|f| f.store = Some("a".into())), 1);
    assert_eq!(by(&|f| f.harness = Some("codex".into())), 1);
    assert_eq!(by(&|f| f.harness = Some("nap".into())), 1);
    assert_eq!(by(&|f| f.model = Some("m2".into())), 1);
    assert_eq!(by(&|f| f.kind = Some("worker".into())), 2);
    assert_eq!(by(&|f| f.ticket = Some("GUZ-1".into())), 1);
    assert_eq!(by(&|f| f.ticket = Some("unknown".into())), 3);
}

#[test]
fn old_ask_rows_still_match_kind_ask() {
    let at = "2026-11-05T10:00:00Z";
    let rows = [
        row("ask", at),
        row("ask", at),
        row("nap", at),
        row("turn", at),
    ];
    let filter = Filter {
        kind: Some("ask".into()),
        ..Filter::default()
    };
    let report = grouped(Dim::Kind, &rows, &[], &filter);
    assert_eq!(report.total.metered, 2);
}

#[test]
fn an_unpriced_verify_row_is_its_own_role_and_shows_no_price() {
    let row = with(
        with(
            row("verify", "2026-11-05T10:00:00Z"),
            "harness",
            json!("agy"),
        ),
        "cost_usd",
        Value::Null,
    );
    let report = grouped(
        Dim::Kind,
        std::slice::from_ref(&row),
        &[],
        &Filter::default(),
    );
    assert_eq!(keys(&report), ["verify"]);
    assert_eq!(report.groups[0].line(), "verify: no price");
    let only = Filter {
        kind: Some("verify".into()),
        ..Filter::default()
    };
    assert_eq!(
        grouped(Dim::Kind, std::slice::from_ref(&row), &[], &only)
            .total
            .metered,
        1
    );
}

#[test]
fn groups_by_every_dimension() {
    let at = "2026-11-05T10:00:00Z";
    let rows = [
        with(
            with(row("turn", at), "run", json!("r1")),
            "store",
            json!("s1"),
        ),
        with(
            with(row("nap", at), "model", Value::Null),
            "run",
            json!("r2"),
        ),
        worker("w1", at),
    ];
    let workers = [spawn("w1", "2026-11-05T09:00:00Z", "GUZ-1", "claude")];
    let of = |dim| keys(&grouped(dim, &rows, &workers, &Filter::default())).join(",");
    assert_eq!(of(Dim::Kind), "main,nap,worker");
    assert_eq!(of(Dim::Harness), "main,nap,claude");
    assert_eq!(of(Dim::Store), "s1,unknown");
    assert_eq!(of(Dim::Model), "(model missing),claude-haiku-5-5");
    assert_eq!(of(Dim::Ticket), "GUZ-1,unknown");
    assert_eq!(of(Dim::Run), "r1,r2,unknown");
}

#[test]
fn computed_cost_is_its_own_est_series() {
    let report = grouped(
        Dim::Kind,
        &[worker("w1", "2026-11-05T10:00:00Z")],
        &[],
        &Filter::default(),
    );
    let group = &report.groups[0];
    assert!(known(group.est).is_some_and(|usd| usd > 0.0));
    assert!(group.line().contains("est."), "{}", group.line());
}

fn with_harness_cost(value: Value) -> Value {
    with(
        with(value, "cost_usd", json!(0.5)),
        "cost_source",
        json!("harness"),
    )
}

fn opencode(model: &str) -> Value {
    with(
        with(
            worker("w1", "2026-11-05T10:00:00Z"),
            "harness",
            json!("opencode"),
        ),
        "model",
        json!(model),
    )
}

#[test]
fn a_harness_cost_never_replaces_the_list_price() {
    for priced in [
        row("nap", "2026-11-05T10:00:00Z"),
        row("ask", "2026-11-05T10:00:00Z"),
        opencode("openai/gpt-6.1-sol"),
    ] {
        let list = grouped(
            Dim::Model,
            std::slice::from_ref(&priced),
            &[],
            &Filter::default(),
        );
        let report = grouped(
            Dim::Model,
            &[with_harness_cost(priced)],
            &[],
            &Filter::default(),
        );
        let group = &report.groups[0];
        assert_eq!(known(group.est), known(list.groups[0].est));
        assert!(group.cost_label().ends_with("est."), "{}", group.line());
        assert!(!group.line().contains("0.50"), "{}", group.line());
    }
}

#[test]
fn a_harness_cost_without_a_list_price_reads_no_price() {
    for unpriced in [
        opencode("kimi"),
        with(
            row("nap", "2026-11-05T10:00:00Z"),
            "model",
            json!("no-such-model"),
        ),
    ] {
        let model = unpriced["model"].as_str().unwrap_or_default().to_string();
        let report = grouped(
            Dim::Model,
            &[with_harness_cost(unpriced)],
            &[],
            &Filter::default(),
        );
        assert_eq!(report.total.state(), Some(NO_PRICE));
        assert_eq!(report.groups[0].line(), format!("{model}: no price"));
    }
}

#[test]
fn a_missing_model_is_labelled_in_the_group_line() {
    let rows = [with(
        row("ask", "2026-11-05T10:00:00Z"),
        "model",
        Value::Null,
    )];
    let report = grouped(Dim::Model, &rows, &[], &Filter::default());
    assert!(report.groups[0].line().starts_with("(model missing)"));
}

#[test]
fn an_openai_prefixed_opencode_row_is_an_estimate_never_reported() {
    let rows = [with(
        with(
            worker("w1", "2026-11-05T10:00:00Z"),
            "harness",
            json!("opencode"),
        ),
        "model",
        json!("openai/gpt-6.1-sol"),
    )];
    let report = grouped(Dim::Model, &rows, &[], &Filter::default());
    let group = &report.groups[0];
    assert_eq!(group.key, "gpt-6.1-sol");
    assert!(known(group.est).is_some());
    assert!(
        group.cost_label().ends_with("est."),
        "{}",
        group.cost_label()
    );
}

#[test]
fn a_codex_gpt_6_1_sol_row_stays_excluded_from_dollars() {
    let rows = [with(
        with(
            worker("w1", "2026-11-05T10:00:00Z"),
            "harness",
            json!("codex"),
        ),
        "model",
        json!("gpt-6.1-sol"),
    )];
    let report = grouped(Dim::Model, &rows, &[], &Filter::default());
    let group = &report.groups[0];
    assert_eq!(group.excluded, 1);
    assert_eq!(known(group.est), None);
    assert_eq!(group.line(), "gpt-6.1-sol: excluded");
}

#[test]
fn a_marked_codex_row_joins_the_dollar_totals() {
    let at = "2026-11-05T10:00:00Z";
    let marked = with(
        with(
            with(worker("w1", at), "harness", json!("codex")),
            "model",
            json!("gpt-6.1-sol"),
        ),
        "per_thread_usage",
        json!(true),
    );
    let report = grouped(Dim::Model, &[marked], &[], &Filter::default());
    let group = &report.groups[0];
    assert_eq!(group.excluded, 0);
    assert!(known(group.est).is_some());
    assert_ne!(group.line(), "gpt-6.1-sol: excluded");
}

#[test]
fn a_cursor_with_no_rows_shows_no_data_never_zero() {
    let workers = [spawn("c1", "2026-11-05T09:00:00Z", "GUZ-2", "cursor")];
    let report = grouped(Dim::Harness, &[], &workers, &Filter::default());
    assert_eq!(report.groups[0].line(), "cursor: no data");
    assert!(!report.groups[0].line().contains("0.00"));
}

#[test]
fn codex_tokens_count_but_its_dollars_stay_out_of_the_totals() {
    let at = "2026-11-05T10:00:00Z";
    let rows = [
        with(
            with(worker("w1", at), "harness", json!("codex")),
            "model",
            json!("gpt-5"),
        ),
        worker("w2", at),
    ];
    let report = grouped(Dim::Harness, &rows, &[], &Filter::default());
    let codex = report.groups.iter().find(|g| g.key == "codex").unwrap();
    assert_eq!((codex.tokens.input, codex.excluded), (100, 1));
    assert_eq!(known(codex.est), None);
    let claude = report.groups.iter().find(|g| g.key == "claude").unwrap();
    assert_eq!(known(report.total.est), known(claude.est));
    assert_eq!(report.total.tokens.input, 200);
}

#[test]
fn daily_buckets_use_the_local_day() {
    let rows = [
        row("ask", "2026-11-05T21:00:00Z"),
        row("ask", "2026-11-05T23:30:00Z"),
        row("ask", "2026-11-06T00:30:00Z"),
    ];
    let (ledger, windows) = ledger(&rows, &[], &TicketKeys::default());
    let overrides: BTreeMap<String, PriceOverride> = BTreeMap::new();
    let provider = provider(ProviderId::Anthropic);
    let pricing = Pricing {
        provider: provider.as_ref(),
        overrides: &overrides,
    };
    let zone = FixedOffset::east_opt(2 * 3600).unwrap();
    let report = daily(&ledger, &windows, &Filter::default(), &zone, &pricing);
    let days: Vec<_> = report
        .groups
        .iter()
        .map(|g| (g.key.as_str(), g.metered))
        .collect();
    assert_eq!(days, [("2026-11-05", 1), ("2026-11-06", 2)]);
}

#[test]
fn cache_hit_rate_is_reads_over_all_prompt_tokens() {
    let mut value = row("ask", "2026-11-05T10:00:00Z");
    value["input_tokens"] = json!(50);
    value["cache_creation_input_tokens"] = json!(50);
    value["cache_read_input_tokens"] = json!(900);
    let report = grouped(Dim::Model, &[value], &[], &Filter::default());
    let rate = report.groups[0].cache_hit_rate().unwrap();
    assert!((rate - 0.9).abs() < 1e-9);
    assert_eq!(Group::default().cache_hit_rate(), None);
}

#[test]
fn the_usage_line_reads_an_optional_store() {
    let with_store: UsageLine = serde_json::from_str(r#"{"store":"s1"}"#).unwrap();
    let without: UsageLine = serde_json::from_str("{}").unwrap();
    assert_eq!(
        (with_store.store.as_deref(), without.store),
        (Some("s1"), None)
    );
}

#[test]
fn a_codex_group_line_says_excluded_never_a_price() {
    let rows = [with(
        with(
            worker("w1", "2026-11-05T10:00:00Z"),
            "harness",
            json!("codex"),
        ),
        "model",
        json!("gpt-5"),
    )];
    let report = grouped(Dim::Harness, &rows, &[], &Filter::default());
    assert_eq!(report.groups[0].line(), "codex: excluded");
}

#[test]
fn a_mixed_group_line_keeps_the_known_dollars_and_flags_the_excluded_rows() {
    let at = "2026-11-05T10:00:00Z";
    let rows = [
        with(worker("w1", at), "harness", json!("codex")),
        worker("w2", at),
    ];
    let report = grouped(Dim::Kind, &rows, &[], &Filter::default());
    let line = report.groups[0].line();
    assert!(
        line.contains("est.") && line.ends_with("+ excluded"),
        "{line}"
    );
}

#[test]
fn a_local_day_names_its_english_weekday() {
    assert_eq!(weekday("2026-11-05"), Some("Thu"));
    assert_eq!(weekday("2026-11-08"), Some("Sun"));
    assert_eq!(weekday("2026-11-09"), Some("Mon"));
    assert_eq!(weekday("2026-11-10"), Some("Tue"));
}

#[test]
fn text_that_is_not_a_day_has_no_weekday() {
    assert_eq!(weekday("total"), None);
    assert_eq!(weekday("2026-13-40"), None);
    assert_eq!(weekday(""), None);
}

fn model_row(harness: &str, model: &str) -> Value {
    with(
        with(
            row("ask", "2026-11-05T10:00:00Z"),
            "harness",
            json!(harness),
        ),
        "model",
        json!(model),
    )
}

fn sol_rows() -> [Value; 2] {
    [
        model_row("opencode", "openai/gpt-6.1-sol"),
        model_row("codex", "gpt-6.1-sol"),
    ]
}

#[test]
fn an_openai_prefixed_model_and_its_bare_id_share_one_model_group() {
    let report = grouped(Dim::Model, &sol_rows(), &[], &Filter::default());
    assert_eq!(keys(&report), ["gpt-6.1-sol"]);
    let group = &report.groups[0];
    assert_eq!((group.metered, group.excluded), (2, 1));
    assert!(known(group.est).is_some());
}

#[test]
fn a_merged_model_group_shows_the_estimate_and_the_excluded_part() {
    let report = grouped(Dim::Model, &sol_rows(), &[], &Filter::default());
    let line = report.groups[0].line();
    assert!(
        line.starts_with("gpt-6.1-sol ") && line.contains("est.") && line.ends_with("+ excluded"),
        "{line}"
    );
}

#[test]
fn the_model_filter_matches_the_prefixed_and_the_bare_id_alike() {
    for wanted in ["gpt-6.1-sol", "openai/gpt-6.1-sol"] {
        let filter = Filter {
            model: Some(wanted.into()),
            ..Filter::default()
        };
        let report = grouped(Dim::Model, &sol_rows(), &[], &filter);
        assert_eq!(report.total.metered, 2, "{wanted}");
    }
}

#[test]
fn other_provider_prefixes_stay_separate_model_groups() {
    let rows = [
        model_row("opencode", "github-copilot/gpt-6.1-sol"),
        model_row("codex", "gpt-6.1-sol"),
    ];
    let report = grouped(Dim::Model, &rows, &[], &Filter::default());
    assert_eq!(keys(&report), ["github-copilot/gpt-6.1-sol", "gpt-6.1-sol"]);
}

#[test]
fn a_bracketed_model_variant_stays_apart_from_its_bare_id() {
    let rows = [
        model_row("claude", "claude-opus-5-5[1m]"),
        model_row("claude", "claude-opus-5-5"),
    ];
    let report = grouped(Dim::Model, &rows, &[], &Filter::default());
    assert_eq!(keys(&report), ["claude-opus-5-5", "claude-opus-5-5[1m]"]);
}

#[test]
fn a_row_ticket_groups_without_any_spawn_window() {
    let rows = [
        with(
            worker("w1", "2026-11-05T10:00:00Z"),
            "ticket",
            json!("GUZ-7"),
        ),
        with(
            worker("w2", "2026-11-05T10:01:00Z"),
            "ticket",
            json!("GUZ-7"),
        ),
        worker("w3", "2026-11-05T10:02:00Z"),
    ];
    let report = grouped(Dim::Ticket, &rows, &[], &Filter::default());
    assert_eq!(keys(&report), ["GUZ-7", "unknown"]);
}

#[test]
fn a_row_ticket_wins_over_the_spawn_window() {
    let rows = [with(
        worker("w1", "2026-11-05T10:05:00Z"),
        "ticket",
        json!("GUZ-2"),
    )];
    let workers = [spawn("w1", "2026-11-05T10:00:00Z", "GUZ-1", "claude")];
    let report = grouped(Dim::Ticket, &rows, &workers, &Filter::default());
    assert_eq!(keys(&report), ["GUZ-2"]);
}

#[test]
fn the_ticket_filter_matches_the_row_ticket() {
    let rows = [
        with(
            worker("w1", "2026-11-05T10:00:00Z"),
            "ticket",
            json!("GUZ-7"),
        ),
        worker("w2", "2026-11-05T10:01:00Z"),
    ];
    let filter = Filter {
        ticket: Some("GUZ-7".into()),
        ..Filter::default()
    };
    let report = grouped(Dim::Ticket, &rows, &[], &filter);
    assert_eq!(keys(&report), ["GUZ-7"]);
}

#[test]
fn a_ticket_shaped_worker_id_is_the_ticket_when_nothing_else_names_one() {
    let rows = [worker("GUZ-5", "2026-11-05T10:00:00Z")];
    let report = grouped_with(Dim::Ticket, &rows, &[], &Filter::default(), &linear_guz());
    assert_eq!(keys(&report), ["GUZ-5"]);
}

#[test]
fn a_spawn_window_without_a_ticket_falls_back_to_the_worker_id() {
    let rows = [worker("GUZ-5", "2026-11-05T10:05:00Z")];
    let workers = [json!({
        "at": "2026-11-05T10:00:00Z", "worker_id": "GUZ-5", "event": "spawn", "harness": "claude"
    })];
    let report = grouped_with(
        Dim::Ticket,
        &rows,
        &workers,
        &Filter::default(),
        &linear_guz(),
    );
    assert_eq!(keys(&report), ["GUZ-5"]);
}

#[test]
fn the_worker_id_fallback_needs_a_configured_key() {
    let rows = [worker("GUZ-5", "2026-11-05T10:00:00Z")];
    let report = grouped(Dim::Ticket, &rows, &[], &Filter::default());
    assert_eq!(keys(&report), ["unknown"]);
}

#[test]
fn a_worker_id_that_is_not_a_ticket_stays_unknown() {
    let rows = [
        worker("state-machines", "2026-11-05T10:00:00Z"),
        worker("GUZ-x", "2026-11-05T10:01:00Z"),
        worker("OTHER-5", "2026-11-05T10:02:00Z"),
    ];
    let report = grouped_with(Dim::Ticket, &rows, &[], &Filter::default(), &linear_guz());
    assert_eq!(keys(&report), ["unknown"]);
}

#[test]
fn the_spawn_window_and_the_row_ticket_win_over_the_worker_id() {
    let rows = [
        worker("GUZ-5", "2026-11-05T10:05:00Z"),
        with(
            worker("GUZ-5", "2026-11-05T11:05:00Z"),
            "ticket",
            json!("GUZ-8"),
        ),
    ];
    let workers = [spawn("GUZ-5", "2026-11-05T10:00:00Z", "GUZ-1", "claude")];
    let report = grouped_with(
        Dim::Ticket,
        &rows,
        &workers,
        &Filter::default(),
        &linear_guz(),
    );
    assert_eq!(keys(&report), ["GUZ-1", "GUZ-8"]);
}

#[test]
fn the_ticket_filter_matches_the_worker_id_fallback() {
    let rows = [
        worker("GUZ-5", "2026-11-05T10:00:00Z"),
        worker("w1", "2026-11-05T10:01:00Z"),
    ];
    let filter = Filter {
        ticket: Some("GUZ-5".into()),
        ..Filter::default()
    };
    let report = grouped_with(Dim::Ticket, &rows, &[], &filter, &linear_guz());
    assert_eq!(keys(&report), ["GUZ-5"]);
}

fn spawn_in(store: &str, id: &str, at: &str, ticket: &str) -> Value {
    with(spawn(id, at, ticket, "claude"), "store", json!(store))
}

fn close_in(store: &str, id: &str, at: &str) -> Value {
    json!({"at": at, "worker_id": id, "event": "close", "store": store})
}

fn worker_in(store: &str, id: &str, at: &str) -> Value {
    with(worker(id, at), "store", json!(store))
}

fn ticket_totals(report: &Report) -> Vec<(&str, u64)> {
    report
        .groups
        .iter()
        .map(|group| (group.key.as_str(), group.tokens.output))
        .collect()
}

#[test]
fn a_worker_id_reused_in_two_stores_keeps_each_stores_ticket() {
    let workers = [
        spawn_in("/a", "w1", "2026-11-05T10:00:00Z", "GUZ-1"),
        spawn_in("/b", "w1", "2026-11-05T10:00:00Z", "GUZ-2"),
    ];
    let rows = [
        worker_in("/a", "w1", "2026-11-05T10:30:00Z"),
        worker_in("/b", "w1", "2026-11-05T10:31:00Z"),
        worker_in("/b", "w1", "2026-11-05T10:32:00Z"),
    ];
    let report = grouped(Dim::Ticket, &rows, &workers, &Filter::default());
    assert_eq!(ticket_totals(&report), [("GUZ-1", 10), ("GUZ-2", 20)]);
}

#[test]
fn a_store_with_no_window_for_the_id_does_not_borrow_another_stores_ticket() {
    let workers = [spawn_in("/a", "w1", "2026-11-05T10:00:00Z", "GUZ-1")];
    let rows = [worker_in("/b", "w1", "2026-11-05T10:30:00Z")];
    let report = grouped(Dim::Ticket, &rows, &workers, &Filter::default());
    assert_eq!(keys(&report), ["unknown"]);
}

#[test]
fn a_close_in_one_store_does_not_end_the_window_of_another() {
    let workers = [
        spawn_in("/a", "w1", "2026-11-05T10:00:00Z", "GUZ-1"),
        spawn_in("/b", "w1", "2026-11-05T10:30:00Z", "GUZ-2"),
        close_in("/a", "w1", "2026-11-05T11:00:00Z"),
    ];
    let rows = [worker_in("/b", "w1", "2026-11-05T12:00:00Z")];
    let report = grouped(Dim::Ticket, &rows, &workers, &Filter::default());
    assert_eq!(keys(&report), ["GUZ-2"]);
}

#[test]
fn a_row_or_a_spawn_without_a_store_still_joins_by_worker_id() {
    let workers = [
        spawn_in("/a", "w1", "2026-11-05T10:00:00Z", "GUZ-1"),
        spawn("w2", "2026-11-05T10:00:00Z", "GUZ-2", "claude"),
    ];
    let rows = [
        worker("w1", "2026-11-05T10:30:00Z"),
        worker_in("/a", "w2", "2026-11-05T10:30:00Z"),
    ];
    let report = grouped(Dim::Ticket, &rows, &workers, &Filter::default());
    assert_eq!(keys(&report), ["GUZ-1", "GUZ-2"]);
}

#[test]
fn a_canonical_store_filter_admits_a_row_recorded_under_the_canonical_store() {
    let at = "2026-11-05T10:00:00Z";
    let rows = [
        with(row("ask", at), "store", json!("/private/tmp/x/store")),
        with(row("ask", at), "store", json!("/tmp/x/store")),
    ];
    let filter = Filter {
        store: Some("/private/tmp/x/store".into()),
        ..Filter::default()
    };
    assert_eq!(grouped(Dim::Kind, &rows, &[], &filter).total.metered, 1);
}

#[test]
fn a_canonical_store_filter_keeps_the_ticket_of_a_window_in_the_same_store() {
    let store = "/private/tmp/x/store";
    let rows = [worker_in(store, "w1", "2026-11-05T10:00:00Z")];
    let workers = [spawn_in(store, "w1", "2026-11-05T09:00:00Z", "GUZ-1")];
    let filter = Filter {
        store: Some(store.into()),
        ..Filter::default()
    };
    let report = grouped(Dim::Ticket, &rows, &workers, &filter);
    assert_eq!(keys(&report), ["GUZ-1"]);
}
#[test]
fn agy_mixed_day_chart_marks_partial_price() {
    let at = "2026-11-05T10:00:00Z";
    let agy = with(worker("a", at), "harness", json!("agy"));
    let (ledger, windows) = ledger(&[agy, row("ask", at)], &[], &TicketKeys::default());
    let overrides = BTreeMap::new();
    let provider = provider(ProviderId::Anthropic);
    let pricing = Pricing {
        provider: provider.as_ref(),
        overrides: &overrides,
    };
    let report = daily(
        &ledger,
        &windows,
        &Filter::default(),
        &chrono::Utc,
        &pricing,
    );
    let svg = chart::daily_svg(
        &report.groups,
        &chart::Heading {
            title: "test",
            subtitle: "test",
        },
    );
    assert!(svg.contains("* = some rows have no price"), "{svg}");
}

#[test]
fn claude_fable_5_2_row_is_priced_in_usage_report() {
    let rows = [json!({
        "kind": "subagent",
        "at": "2026-11-10T21:09:10Z",
        "harness": "claude",
        "model": "claude-fable-5-2",
        "cost_usd": null,
        "input_tokens": 1_000_000,
        "output_tokens": 100_000,
        "cache_creation_input_tokens": 300_000,
        "cache_read_input_tokens": 2_000_000,
        "cache_write_5m": 200_000,
        "cache_write_1h": 100_000,
    })];
    let report = grouped(Dim::Model, &rows, &[], &Filter::default());
    assert_eq!(keys(&report), ["claude-fable-5-2"]);
    let group = &report.groups[0];
    assert_eq!(group.state(), None);
    let cost = known(group.est).expect("estimated cost should be present");
    assert!((cost - 16.0).abs() < 1e-9, "got {cost}");
}

#[test]
fn neon_override_prices_turns_and_workers_once() {
    let overrides = BTreeMap::from([(
        "gemini-4-neon".to_string(),
        PriceOverride {
            input: 2.0,
            cache_read: Some(1.0),
            output: Some(4.0),
            ..Default::default()
        },
    )]);
    let provider = provider(ProviderId::Anthropic);
    let pricing = Pricing {
        provider: provider.as_ref(),
        overrides: &overrides,
    };
    let table = builtin_prices(provider.as_ref());
    for (harness, model) in [("agy", "gemini-4-neon-high"), ("fx", "gemini-4-neon")] {
        let mut line = UsageLine {
            kind: "turn".into(),
            at: "2026-11-05T10:00:00Z".into(),
            harness: Some(harness.into()),
            model: Some(model.into()),
            input_tokens: 1_000_000,
            output_tokens: 500_000,
            reasoning_tokens: Some(200_000),
            cache_read_input_tokens: 1_000_000,
            ..Default::default()
        };
        assert_eq!(computed_usd(&line, &pricing, &table).known, Some(5.0));
        line.cache_creation_input_tokens = 1;
        assert!(computed_usd(&line, &pricing, &table).known.is_none());
        line.cache_creation_input_tokens = 0;
        line.kind = "worker".into();
        assert_eq!(computed_usd(&line, &pricing, &table).known, Some(5.0));
    }
}

#[test]
fn a_thread_store_path_names_its_thread() {
    let thread = thread_of_store("/home/me/.ralph/chat/threads/t8").map(String::from);
    assert_eq!(thread.as_deref(), Some("t8"));
}

#[test]
fn the_main_store_path_has_no_thread() {
    assert_eq!(thread_of_store("/home/me/.ralph/chat"), None);
}

#[test]
fn a_store_under_a_folder_not_named_threads_has_no_thread() {
    assert_eq!(thread_of_store("/home/me/stores/t8"), None);
}

#[test]
fn usage_by_thread_groups_old_rows_by_their_store() {
    let at = "2026-11-05T10:00:00Z";
    let rows = [
        with(row("turn", at), "store", json!("/s/chat")),
        with(row("turn", at), "store", json!("/s/chat/threads/t8")),
        with(worker("w1", at), "store", json!("/s/chat/threads/t8")),
        row("nap", at),
    ];
    let report = grouped(Dim::Thread, &rows, &[], &Filter::default());
    assert_eq!(keys(&report).join(","), "main,t8,unknown");
    assert_eq!(report.groups[1].metered, 2);
}

#[test]
fn usage_by_send_it_sums_each_run_apart() {
    let at = "2026-11-05T10:00:00Z";
    let sent = |run: &str| with(row("turn", at), "send_it_run", json!(run));
    let rows = [sent("a1@t1"), sent("a1@t1"), sent("a1@t2"), row("turn", at)];
    let report = grouped(Dim::SendIt, &rows, &[], &Filter::default());
    assert_eq!(keys(&report).join(","), "a1@t1,a1@t2,unknown");
    assert_eq!(report.groups[0].metered, 2);
}
