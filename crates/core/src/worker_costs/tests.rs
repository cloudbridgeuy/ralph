use super::usage_report::model_view::{cells, cost_rows, costs_view, total_row, CostRow};
use super::*;
use crate::wire::price::PriceOverride;
use crate::wire::provider::{provider, ProviderId};
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn with_pricing<T>(overrides: &BTreeMap<String, PriceOverride>, f: impl Fn(&Pricing) -> T) -> T {
    let provider = provider(ProviderId::Anthropic);
    f(&Pricing {
        provider: provider.as_ref(),
        overrides,
    })
}

fn rows_of(usage: &str) -> Vec<CostRow> {
    with_pricing(&BTreeMap::new(), |pricing| cost_rows(usage, None, pricing))
}

fn view_of(usage: &str) -> String {
    with_pricing(&BTreeMap::new(), |pricing| costs_view(usage, None, pricing))
}

fn jsonl(rows: &[Value]) -> String {
    rows.iter()
        .map(|row| {
            let mut row = row.clone();
            row["at"] = row
                .get("at")
                .cloned()
                .unwrap_or(json!("2026-11-05T10:00:00Z"));
            format!("{row}\n")
        })
        .collect()
}

fn turn(run: &str, process_turn: u64, cost: f64) -> Value {
    json!({
        "kind": "turn", "trigger": "user", "run": run, "process_turn": process_turn,
        "cost_usd": cost, "input_tokens": 10, "output_tokens": 5,
        "cache_creation_input_tokens": 100, "cache_read_input_tokens": 1000,
    })
}

fn worker(id: &str, session: &str, model: &str) -> Value {
    json!({
        "kind": "worker", "worker_id": id, "turn_id": 1, "harness": "claude",
        "model": model, "session_id": session, "cost_usd": null,
        "input_tokens": 3, "output_tokens": 7, "cache_creation_input_tokens": 50,
        "cache_read_input_tokens": 400, "cache_write_5m": 20, "cache_write_1h": 30,
    })
}

fn nap(model: &str, cost: f64) -> Value {
    json!({
        "kind": "nap", "harness": "claude", "model": model, "cost_usd": cost,
        "input_tokens": 1, "output_tokens": 2,
        "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0,
    })
}

fn find<'a>(rows: &'a [CostRow], harness: &str, model: &str) -> &'a CostRow {
    rows.iter()
        .find(|row| row.harness == harness && row.model == model)
        .unwrap()
}

fn close(usd: Usd, expected: f64) -> bool {
    usd.known
        .is_some_and(|known| (known - expected).abs() < 1e-9)
}

#[test]
fn groups_by_harness_and_model_with_main_and_nap_first() {
    let usage = jsonl(&[
        worker("GUZ-1", "s1", "claude-opus-5-5"),
        nap("claude-haiku-5-5", 0.01),
        turn("r1", 1, 0.5),
        worker("GUZ-2", "s2", "claude-sonnet-5-5"),
    ]);
    let keys: Vec<(String, String)> = rows_of(&usage)
        .into_iter()
        .map(|row| (row.harness, row.model))
        .collect();
    assert_eq!(
        keys,
        [
            ("main".into(), "unknown".into()),
            ("nap".into(), "claude-haiku-5-5".into()),
            ("claude".into(), "claude-opus-5-5".into()),
            ("claude".into(), "claude-sonnet-5-5".into()),
        ]
    );
}

#[test]
fn thread_merge_digests_count_as_nap() {
    let mut merge = nap("claude-haiku-5-5", 0.02);
    merge["kind"] = json!("merge");
    let rows = rows_of(&jsonl(&[nap("claude-haiku-5-5", 0.01), merge]));
    assert_eq!(rows.len(), 1);
    assert!(close(
        find(&rows, "nap", "claude-haiku-5-5").harness_usd,
        0.03
    ));
}

#[test]
fn tag_rows_count_as_nap() {
    let mut tag = nap("claude-haiku-5-5", 0.02);
    tag["kind"] = json!("tag");
    let rows = rows_of(&jsonl(&[nap("claude-haiku-5-5", 0.01), tag]));
    assert_eq!(rows.len(), 1);
    assert!(close(
        find(&rows, "nap", "claude-haiku-5-5").harness_usd,
        0.03
    ));
}

#[test]
fn ask_rows_show_as_ask() {
    let mut ask = nap("claude-haiku-5-5", 0.04);
    ask["kind"] = json!("ask");
    let rows = rows_of(&jsonl(&[nap("claude-haiku-5-5", 0.01), ask.clone(), ask]));
    let row = find(&rows, "ask", "claude-haiku-5-5");
    assert_eq!(row.runs, Some(2));
    assert!(close(row.harness_usd, 0.08));
    assert!(close(
        find(&rows, "nap", "claude-haiku-5-5").harness_usd,
        0.01
    ));
}

#[test]
fn a_ledger_with_an_old_ask_row_keeps_its_totals() {
    let mut ask = nap("claude-haiku-5-5", 0.04);
    ask["kind"] = json!("ask");
    let rows = rows_of(&jsonl(&[
        turn("r1", 1, 0.5),
        nap("claude-haiku-5-5", 0.01),
        ask,
    ]));
    let row = find(&rows, "ask", "claude-haiku-5-5");
    assert_eq!(row.runs, Some(1));
    assert!(close(row.harness_usd, 0.04));
    assert!(close(total_row(&rows).harness_usd, 0.55));
}

#[test]
fn main_usd_is_the_list_price_and_the_running_total_is_the_harness_cost() {
    let mut main = turn("r1", 1, 9.0);
    main["model"] = json!("claude-haiku-5-5");
    main["cache_write_1h"] = json!(100);
    let mut same_tokens = main.clone();
    same_tokens["kind"] = json!("nap");
    let rows = rows_of(&jsonl(&[main, same_tokens]));
    let main = find(&rows, "main", "claude-haiku-5-5");
    let nap = find(&rows, "nap", "claude-haiku-5-5");
    assert!(close(main.harness_usd, 9.0));
    assert_eq!(main.usd, nap.usd);
    assert!(main.usd.estimate && !main.usd.missing);
}

#[test]
fn main_rows_split_by_model() {
    let mut opus = turn("r1", 1, 0.5);
    opus["model"] = json!("claude-opus-5-5");
    let rows = rows_of(&jsonl(&[opus, turn("r2", 1, 0.25)]));
    assert!(close(
        find(&rows, "main", "claude-opus-5-5").harness_usd,
        0.5
    ));
    assert!(close(find(&rows, "main", "unknown").harness_usd, 0.25));
}

#[test]
fn main_cost_takes_the_last_running_total_per_run() {
    let rows = rows_of(&jsonl(&[
        turn("r1", 1, 0.1),
        turn("r1", 2, 0.3),
        turn("r2", 1, 0.2),
    ]));
    let main = find(&rows, "main", "unknown");
    assert_eq!(main.runs, Some(2));
    assert!(close(main.harness_usd, 0.5));
    assert!(!main.harness_usd.missing);
}

#[test]
fn main_cost_marks_a_run_with_an_uncosted_process() {
    let bare = json!({"kind": "turn", "run": "r1", "process_turn": 1});
    let rows = rows_of(&jsonl(&[turn("r1", 1, 0.1), bare]));
    let main = find(&rows, "main", "unknown");
    assert!(close(main.harness_usd, 0.1));
    assert!(main.harness_usd.missing);
}

#[test]
fn main_cost_sums_every_process_of_a_run() {
    let rows = rows_of(&jsonl(&[
        turn("r1", 1, 0.1),
        turn("r1", 2, 0.3),
        turn("r1", 1, 0.05),
        turn("r1", 2, 0.15),
    ]));
    let main = find(&rows, "main", "unknown");
    assert_eq!(main.runs, Some(1));
    assert!(close(main.harness_usd, 0.45));
}

#[test]
fn pings_count_toward_the_main_cost() {
    let ping = json!({
        "kind": "ping", "run": "r1", "cost_usd": 0.4, "input_tokens": 0,
        "output_tokens": 0, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 9,
    });
    let rows = rows_of(&jsonl(&[turn("r1", 1, 0.3), ping]));
    let main = find(&rows, "main", "unknown");
    assert!(close(main.harness_usd, 0.4));
    assert_eq!(main.tokens.cache_read, 1009);
}

#[test]
fn a_reused_worker_id_counts_each_session() {
    let rows = rows_of(&jsonl(&[
        worker("GUZ-1", "s1", "claude-opus-5-5"),
        worker("GUZ-1", "s1", "claude-opus-5-5"),
        worker("GUZ-1", "s2", "claude-opus-5-5"),
    ]));
    let claude = find(&rows, "claude", "claude-opus-5-5");
    assert_eq!(claude.runs, Some(2));
    assert_eq!(claude.tokens.write_5m, Some(60));
    assert_eq!(claude.tokens.write_1h, Some(90));
    assert_eq!(claude.tokens.output, 21);
}

#[test]
fn worker_rows_are_priced_from_tokens() {
    let rows = rows_of(&jsonl(&[worker("GUZ-1", "s1", "claude-opus-5-5")]));
    assert!(close(
        find(&rows, "claude", "claude-opus-5-5").usd,
        0.000572
    ));
    for (model, expected) in [
        ("claude-opus-5-6", 0.000572),
        ("claude-opus-5-6[1m]", 0.000572),
        ("claude-sonnet-5-6", 0.000286),
        ("claude-sonnet-5-6[1m]", 0.000286),
    ] {
        let rows = rows_of(&jsonl(&[worker("GUZ-1", "s1", model)]));
        assert!(close(find(&rows, "claude", model).usd, expected), "{model}");
    }
}

#[test]
fn unknown_model_shows_no_price() {
    let rows = rows_of(&jsonl(&[worker("GUZ-1", "s1", "gpt-9")]));
    assert_eq!(find(&rows, "claude", "gpt-9").usd.text(), "no price");
}

#[test]
fn an_openai_prefixed_opencode_row_with_no_cost_gets_the_listed_price() {
    let mut line = worker("GUZ-1", "s1", "openai/gpt-6.1-sol");
    line["harness"] = json!("opencode");
    line["cache_creation_input_tokens"] = json!(0);
    line["cache_write_5m"] = json!(0);
    line["cache_write_1h"] = json!(0);
    let rows = rows_of(&jsonl(&[line]));
    let usd = find(&rows, "opencode", "openai/gpt-6.1-sol").usd;
    assert!(usd.known.is_some());
    assert_ne!(usd.text(), "n/a");
}

#[test]
fn a_provider_prefixed_opencode_row_with_no_cost_shows_no_price() {
    let mut line = worker("GUZ-1", "s1", "github-copilot/gpt-6.1-sol");
    line["harness"] = json!("opencode");
    let rows = rows_of(&jsonl(&[line]));
    assert_eq!(
        find(&rows, "opencode", "github-copilot/gpt-6.1-sol")
            .usd
            .text(),
        "no price"
    );
}

#[test]
fn a_claude_cache_write_tier_gap_prices_at_the_1h_rate() {
    let mut gap = worker("GUZ-1", "s1", "claude-opus-5-5");
    gap["cache_creation_input_tokens"] = json!(60);
    let rows = rows_of(&jsonl(&[gap]));
    let usd = find(&rows, "claude", "claude-opus-5-5").usd;
    assert!(close(usd, 0.000652));
    assert_eq!(usd.text(), "~0.00");
}

#[test]
fn claude_cache_writes_without_a_tier_price_like_1h_writes() {
    let mut untiered = nap("claude-haiku-5-5", 0.0);
    untiered["cache_creation_input_tokens"] = json!(1_000_000);
    let mut tiered = untiered.clone();
    tiered["kind"] = json!("ask");
    tiered["cache_write_1h"] = json!(1_000_000);
    let rows = rows_of(&jsonl(&[untiered, tiered]));
    let nap = find(&rows, "nap", "claude-haiku-5-5").usd;
    assert_eq!(nap, find(&rows, "ask", "claude-haiku-5-5").usd);
    assert!(!nap.text().ends_with('+'));
}

fn haiku_row(input: u64, flag: Option<bool>) -> Value {
    let mut row = json!({
        "kind": "worker", "worker_id": "GUZ-1", "turn_id": 1, "harness": "claude",
        "model": "claude-haiku-5-5", "session_id": "s1", "cost_usd": null,
        "input_tokens": input, "output_tokens": 0,
        "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0,
    });
    if let Some(flag) = flag {
        row["long_prompt"] = json!(flag);
    }
    row
}

fn haiku_usd(row: Value) -> f64 {
    let rows = rows_of(&jsonl(&[row]));
    find(&rows, "claude", "claude-haiku-5-5").usd.known.unwrap()
}

#[test]
fn a_harness_cost_is_a_cross_check_and_usd_is_the_list_price_estimate() {
    let mut row = haiku_row(300_000, Some(false));
    row["kind"] = json!("nap");
    row["cost_usd"] = json!(0.5);
    let rows = rows_of(&jsonl(&[row]));
    let nap = find(&rows, "nap", "claude-haiku-5-5");
    assert_eq!(nap.usd.text(), "~0.03");
    assert_eq!(nap.harness_usd.text(), "0.50");
}

#[test]
fn reasoning_tokens_are_part_of_output_and_not_priced_again() {
    let mut plain = haiku_row(0, Some(false));
    plain["output_tokens"] = json!(1_000_000);
    let mut reasoned = plain.clone();
    reasoned["reasoning_tokens"] = json!(400_000);
    assert!((haiku_usd(plain) - haiku_usd(reasoned)).abs() < 1e-12);
}

#[test]
fn a_short_flag_prices_a_large_summed_row_at_the_base_tier() {
    assert!((haiku_usd(haiku_row(300_000, Some(false))) - 0.03).abs() < 1e-9);
}

#[test]
fn a_long_flag_prices_a_small_row_at_the_long_tier() {
    assert!((haiku_usd(haiku_row(10_000, Some(true))) - 0.005).abs() < 1e-9);
}

#[test]
fn a_row_without_the_flag_prices_from_its_sum() {
    assert!((haiku_usd(haiku_row(300_000, None)) - 0.15).abs() < 1e-9);
    assert!((haiku_usd(haiku_row(10_000, None)) - 0.001).abs() < 1e-9);
}

#[test]
fn tier_prompt_follows_the_flag_or_the_sum() {
    assert_eq!(tier_prompt(Some(true), 5), u64::MAX);
    assert_eq!(tier_prompt(Some(false), 5_000_000), 0);
    assert_eq!(tier_prompt(None, 5), 5);
}

#[test]
fn long_prompt_call_uses_the_builtin_table() {
    let call = |model: &str, input: u64| {
        long_prompt_call(
            model,
            &Usage {
                input_uncached: input,
                cache_read: 0,
                cache_writes: Vec::new(),
                output: 0,
                reasoning: None,
                other: Vec::new(),
            },
        )
    };
    assert!(!call("claude-haiku-5-5", 100_000));
    assert!(call("claude-haiku-5-5", 100_001));
    assert!(!call("gpt-6.1-sol", 1_000_000));
}

#[test]
fn an_override_wins_over_the_table() {
    let overrides = BTreeMap::from([(
        "claude-opus-5-5".to_string(),
        PriceOverride {
            input: 1000.0,
            cache_read: Some(0.0),
            cache_write_5m: Some(0.0),
            cache_write_1h: Some(0.0),
            output: Some(0.0),
            ..Default::default()
        },
    )]);
    let usage = jsonl(&[worker("GUZ-1", "s1", "claude-opus-5-5")]);
    let rows = with_pricing(&overrides, |pricing| cost_rows(&usage, None, pricing));
    assert!(close(find(&rows, "claude", "claude-opus-5-5").usd, 0.003));
}

fn codex(model: &str) -> Value {
    json!({
        "kind": "worker", "worker_id": "GUZ-2", "turn_id": 1, "harness": "codex",
        "model": model, "session_id": "th1", "cost_usd": null,
        "input_tokens": 1_000_000, "output_tokens": 500_000, "reasoning_tokens": 400_000,
        "cache_creation_input_tokens": 0, "cache_read_input_tokens": 2_000_000,
    })
}

#[test]
fn codex_rows_price_cached_input_and_skip_reasoning() {
    let rows = rows_of(&jsonl(&[codex("gpt-6.1-sol")]));
    assert!(close(find(&rows, "codex", "gpt-6.1-sol").usd, 7.2));
}

#[test]
fn codex_astra_prices_at_the_prompt_boundary() {
    let mut row = codex("gpt-6.3-astra");
    row["input_tokens"] = json!(100_000);
    row["cache_read_input_tokens"] = json!(100_000);
    row["cache_creation_input_tokens"] = json!(72_000);
    row["output_tokens"] = json!(10_000);
    row["reasoning_tokens"] = json!(4_000);
    let rows = rows_of(&jsonl(&[row.clone()]));
    assert_eq!(find(&rows, "codex", "gpt-6.3-astra").usd.text(), "~1.96");
    row["cache_read_input_tokens"] = json!(100_001);
    let rows = rows_of(&jsonl(&[row]));
    assert_eq!(find(&rows, "codex", "gpt-6.3-astra").usd.text(), "~3.72");
}

#[test]
fn codex_luna_rows_use_the_luna_price() {
    let rows = rows_of(&jsonl(&[codex("gpt-6-luna")]));
    assert!(close(find(&rows, "codex", "gpt-6-luna").usd, 0.37));
}

#[test]
fn codex_cache_writes_without_a_tier_price_at_the_30m_rate() {
    let mut row = codex("gpt-6.1-sol");
    row["cache_creation_input_tokens"] = json!(1_000_000);
    let rows = rows_of(&jsonl(&[row, codex("gpt-6.1-sol")]));
    let usd = find(&rows, "codex", "gpt-6.1-sol").usd;
    assert!(close(usd, 16.9));
    assert_eq!(usd.text(), "~16.90");
}

#[test]
fn a_gpt_override_without_a_30m_price_keeps_the_plus() {
    let overrides = BTreeMap::from([(
        "gpt-6.1-sol".to_string(),
        PriceOverride {
            input: 1.0,
            cache_read: Some(0.0),
            cache_write_5m: None,
            cache_write_1h: None,
            output: Some(0.0),
            ..Default::default()
        },
    )]);
    let mut row = codex("gpt-6.1-sol");
    row["cache_creation_input_tokens"] = json!(10);
    let usage = jsonl(&[row]);
    let rows = with_pricing(&overrides, |pricing| cost_rows(&usage, None, pricing));
    assert_eq!(find(&rows, "codex", "gpt-6.1-sol").usd.text(), "~1.00+");
}

#[test]
fn an_override_wins_over_the_openai_table() {
    let overrides = BTreeMap::from([(
        "gpt-6.1-sol".to_string(),
        PriceOverride {
            input: 1.0,
            cache_read: Some(0.0),
            cache_write_5m: None,
            cache_write_1h: None,
            output: Some(0.0),
            ..Default::default()
        },
    )]);
    let usage = jsonl(&[codex("gpt-6.1-sol")]);
    let rows = with_pricing(&overrides, |pricing| cost_rows(&usage, None, pricing));
    assert!(close(find(&rows, "codex", "gpt-6.1-sol").usd, 1.0));
}

#[test]
fn nap_runs_count_rows_and_sum_cost() {
    let rows = rows_of(&jsonl(&[
        nap("claude-haiku-5-5", 0.01),
        nap("claude-haiku-5-5", 0.02),
    ]));
    let nap = find(&rows, "nap", "claude-haiku-5-5");
    assert_eq!(nap.runs, Some(2));
    assert_eq!(nap.harness_usd.text(), "0.03");
}

#[test]
fn skips_unknown_kinds_and_bad_lines() {
    let usage = format!("not json\n{}\n", json!({"kind": "other"}));
    assert_eq!(view_of(&usage), NO_USAGE);
    assert_eq!(view_of(""), NO_USAGE);
}

#[test]
fn table_totals_main_and_computed_worker_cost() {
    let mut heavy = worker("GUZ-1", "s1", "claude-opus-5-5");
    heavy["output_tokens"] = json!(30_000);
    let mut main = with_model(turn("r1", 1, 1.5), "claude-opus-5-5");
    main["cache_write_1h"] = json!(100);
    let view = view_of(&jsonl(&[main, heavy]));
    let lines: Vec<&str> = view.lines().collect();
    assert_eq!(lines.len(), 5);
    assert!(lines[0].starts_with("| HARNESS | MODEL | RUNS |"));
    assert_eq!(
        lines[2],
        "| main | claude-opus-5-5 | 1 | 10 | 5 | 1.0k | 100 | – | 100 | – | ~0.00 | 1.50 |"
    );
    assert_eq!(
        lines[3],
        "| claude | claude-opus-5-5 | 1 | 3 | 30.0k | 400 | 50 | 20 | 30 | – | ~0.60 | n/a |"
    );
    assert_eq!(
        lines[4],
        "| total |  |  | 13 | 30.0k | 1.4k | 150 | 20+ | 130 | – | ~0.60 | 1.50+ |"
    );
}

#[test]
fn counts_scale_to_one_decimal() {
    assert_eq!(count(999), "999");
    assert_eq!(count(1_250), "1.2k");
    assert_eq!(count(3_100_000), "3.1M");
    assert_eq!(count(2_000_000_000), "2.0B");
}

fn with_model(mut row: Value, model: &str) -> Value {
    row["model"] = json!(model);
    row
}

#[test]
fn one_run_with_a_late_model_counts_once() {
    let rows = rows_of(&jsonl(&[
        turn("r1", 1, 0.1),
        with_model(turn("r1", 2, 0.5), "claude-opus-5-5"),
    ]));
    let mains: Vec<&CostRow> = rows.iter().filter(|row| row.harness == "main").collect();
    assert_eq!(mains.len(), 1);
    assert_eq!(mains[0].model, "claude-opus-5-5");
    assert_eq!(mains[0].runs, Some(1));
    assert!(close(mains[0].harness_usd, 0.5));
    assert!(close(total_row(&rows).harness_usd, 0.5));
}

#[test]
fn relaunched_processes_cost_in_their_own_model_group() {
    let rows = rows_of(&jsonl(&[
        with_model(turn("r1", 1, 0.2), "claude-opus-5-5"),
        with_model(turn("r1", 2, 0.4), "claude-opus-5-5"),
        turn("r1", 1, 0.05),
        with_model(turn("r1", 2, 0.15), "claude-sonnet-5-5"),
    ]));
    let opus = find(&rows, "main", "claude-opus-5-5");
    let sonnet = find(&rows, "main", "claude-sonnet-5-5");
    assert_eq!(opus.runs, Some(1));
    assert_eq!(sonnet.runs, Some(1));
    assert!(close(opus.harness_usd, 0.4));
    assert!(close(sonnet.harness_usd, 0.15));
    assert!(close(total_row(&rows).harness_usd, 0.55));
}

#[test]
fn a_relaunch_without_cost_marks_only_its_own_model_and_the_total() {
    let mut bare = with_model(turn("r1", 1, 0.0), "claude-sonnet-5-5");
    bare.as_object_mut().unwrap().remove("cost_usd");
    let view = view_of(&jsonl(&[
        with_model(turn("r1", 1, 0.2), "claude-opus-5-5"),
        bare,
    ]));
    let lines: Vec<&str> = view.lines().collect();
    assert_eq!(lines.len(), 5);
    assert!(lines[2].starts_with("| main | claude-opus-5-5 | 1 |"));
    assert!(lines[2].ends_with("| 0.20 |"));
    assert!(lines[3].starts_with("| main | claude-sonnet-5-5 | 1 |"));
    assert!(lines[3].ends_with("| n/a |"));
    assert!(lines[4].starts_with("| total |"));
    assert!(lines[4].ends_with("| 0.20+ |"));
}

#[test]
fn builtin_prices_list_each_openai_model_once() {
    let rows = |id| {
        builtin_prices(provider(id).as_ref())
            .entries
            .iter()
            .filter(|entry| entry.model == "gpt-6-astra")
            .count()
    };
    assert_eq!(rows(ProviderId::OpenAi), 1);
    assert_eq!(rows(ProviderId::Anthropic), 1);
}

fn legacy_worker(id: &str, session: &str, model: &str) -> Value {
    let mut row = worker(id, session, model);
    let object = row.as_object_mut().unwrap();
    object.remove("cache_write_5m");
    object.remove("cache_write_1h");
    row
}

#[test]
fn a_group_with_no_recorded_tiers_shows_unknown_5m_and_1h() {
    let rows = rows_of(&jsonl(&[legacy_worker("GUZ-1", "s1", "claude-opus-5-5")]));
    let cells = cells(find(&rows, "claude", "claude-opus-5-5"));
    assert_eq!((cells[7].as_str(), cells[8].as_str()), ("–", "–"));
}

#[test]
fn a_group_mixing_recorded_and_unrecorded_tiers_marks_the_sum_partial() {
    let rows = rows_of(&jsonl(&[
        worker("GUZ-1", "s1", "claude-opus-5-5"),
        legacy_worker("GUZ-2", "s2", "claude-opus-5-5"),
    ]));
    let row = find(&rows, "claude", "claude-opus-5-5");
    let cells = cells(row);
    assert_eq!((cells[7].as_str(), cells[8].as_str()), ("20+", "30+"));
}

#[test]
fn a_group_with_every_tier_recorded_has_no_partial_mark() {
    let rows = rows_of(&jsonl(&[
        worker("GUZ-1", "s1", "claude-opus-5-5"),
        worker("GUZ-2", "s2", "claude-opus-5-5"),
    ]));
    let cells = cells(find(&rows, "claude", "claude-opus-5-5"));
    assert_eq!((cells[7].as_str(), cells[8].as_str()), ("40", "60"));
}

#[test]
fn a_recorded_zero_tier_is_a_known_zero() {
    let mut row = worker("GUZ-1", "s1", "claude-opus-5-5");
    row["cache_write_5m"] = json!(0);
    let rows = rows_of(&jsonl(&[row]));
    let cells = cells(find(&rows, "claude", "claude-opus-5-5"));
    assert_eq!(cells[7], "0");
}

#[test]
fn the_total_row_marks_a_partial_tier_from_any_group() {
    let rows = rows_of(&jsonl(&[
        worker("GUZ-1", "s1", "claude-opus-5-5"),
        legacy_worker("GUZ-2", "s2", "claude-sonnet-5-5"),
    ]));
    let total = cells(&total_row(&rows));
    assert_eq!((total[7].as_str(), total[8].as_str()), ("20+", "30+"));
}

fn with_reasoning(mut row: Value, tokens: u64) -> Value {
    row["reasoning_tokens"] = json!(tokens);
    row
}

#[test]
fn a_group_mixing_recorded_and_unrecorded_reasoning_marks_the_sum_partial() {
    let rows = rows_of(&jsonl(&[
        with_reasoning(worker("GUZ-1", "s1", "claude-opus-5-5"), 4),
        worker("GUZ-2", "s2", "claude-opus-5-5"),
    ]));
    let cells = cells(find(&rows, "claude", "claude-opus-5-5"));
    assert_eq!(cells[9], "4+");
}

#[test]
fn reasoning_recorded_by_every_row_has_no_partial_mark() {
    let rows = rows_of(&jsonl(&[
        with_reasoning(worker("GUZ-1", "s1", "claude-opus-5-5"), 4),
        with_reasoning(worker("GUZ-2", "s2", "claude-opus-5-5"), 5),
    ]));
    let cells = cells(find(&rows, "claude", "claude-opus-5-5"));
    assert_eq!(cells[9], "9");
}

#[test]
fn the_total_row_marks_partial_reasoning_from_any_group() {
    let rows = rows_of(&jsonl(&[
        with_reasoning(worker("GUZ-1", "s1", "claude-opus-5-5"), 4),
        worker("GUZ-2", "s2", "claude-sonnet-5-5"),
    ]));
    assert_eq!(cells(&total_row(&rows))[9], "4+");
}

#[test]
fn a_cursor_row_with_an_unpriced_model_shows_unknown_cost_not_zero() {
    let mut line = worker(
        "GUZ-1",
        "s1",
        "grok-4.7[context=256k,reasoning_effort=high]",
    );
    line["harness"] = json!("cursor");
    let rows = rows_of(&jsonl(&[line]));
    let usd = find(
        &rows,
        "cursor",
        "grok-4.7[context=256k,reasoning_effort=high]",
    )
    .usd;
    assert_eq!(usd.text(), "no price");
    assert_eq!(usd.known, None);
}

fn golden_model_usage() -> String {
    let at = |mut row: Value, at: &str| {
        row["at"] = json!(at);
        row
    };
    jsonl(&[
        at(turn("r1", 1, 0.5), "2026-11-05T09:00:00Z"),
        at(turn("r1", 2, 0.75), "2026-11-05T09:30:00Z"),
        at(turn("r1", 3, 1.25), "2026-11-06T09:00:00Z"),
        at(turn("r2", 1, 0.4), "2026-11-06T10:00:00Z"),
        at(nap("claude-haiku-5-5", 0.01), "2026-11-05T10:00:00Z"),
        at(nap("claude-haiku-5-5", 0.02), "2026-11-06T10:30:00Z"),
        at(
            worker("w1", "s1", "claude-sonnet-5-5"),
            "2026-11-05T11:00:00Z",
        ),
        at(
            worker("w1", "s2", "claude-sonnet-5-5"),
            "2026-11-06T11:00:00Z",
        ),
        at(
            json!({
                "kind": "worker", "worker_id": "w2", "harness": "opencode", "model": "kimi",
                "session_id": "s9", "cost_usd": 0.3, "cost_source": "harness",
                "input_tokens": 40, "output_tokens": 9, "reasoning_tokens": 4,
                "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0,
            }),
            "2026-11-06T12:00:00Z",
        ),
        at(
            json!({
                "kind": "ask", "harness": "claude", "cost_usd": 0.2, "input_tokens": 500,
                "output_tokens": 50, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0,
            }),
            "2026-11-06T13:00:00Z",
        ),
    ])
}

#[test]
fn golden_model_view_stays_byte_for_byte() {
    let usage = golden_model_usage();
    let since = window::instant("2026-11-06T00:00:00Z");
    let out = with_pricing(&BTreeMap::new(), |pricing| {
        [
            costs_view(&usage, None, pricing),
            costs_view(&usage, since, pricing),
        ]
        .join("\n\n")
    });
    assert_eq!(out, GOLDEN_MODEL_VIEW);
}

const GOLDEN_MODEL_VIEW: &str = r#"| HARNESS | MODEL | RUNS | INPUT | OUTPUT | CACHE READ | CACHE WRITE | 5M | 1H | REASONING | USD | HARNESS USD |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| main | unknown | 2 | 40 | 20 | 4.0k | 400 | – | – | – | no price | 1.65 |
| nap | claude-haiku-5-5 | 2 | 2 | 4 | 0 | 0 | – | – | – | ~0.00 | 0.03 |
| ask | unknown | 1 | 500 | 50 | 0 | 0 | – | – | – | no price | 0.20 |
| claude | claude-sonnet-5-5 | 2 | 6 | 14 | 800 | 100 | 40 | 60 | – | ~0.00 | n/a |
| opencode | kimi | 1 | 40 | 9 | 0 | 0 | – | – | 4 | no price | 0.30 |
| total |  |  | 588 | 97 | 4.8k | 500 | 40+ | 60+ | 4+ | ~0.00+ | 2.18+ |

| HARNESS | MODEL | RUNS | INPUT | OUTPUT | CACHE READ | CACHE WRITE | 5M | 1H | REASONING | USD | HARNESS USD |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| main | unknown | 2 | 20 | 10 | 2.0k | 200 | – | – | – | no price | 0.90 |
| nap | claude-haiku-5-5 | 1 | 1 | 2 | 0 | 0 | – | – | – | ~0.00 | 0.02 |
| ask | unknown | 1 | 500 | 50 | 0 | 0 | – | – | – | no price | 0.20 |
| claude | claude-sonnet-5-5 | 1 | 3 | 7 | 400 | 50 | 20 | 30 | – | ~0.00 | n/a |
| opencode | kimi | 1 | 40 | 9 | 0 | 0 | – | – | 4 | no price | 0.30 |
| total |  |  | 564 | 78 | 2.4k | 250 | 20+ | 30+ | 4+ | ~0.00+ | 1.42+ |"#;

#[test]
fn codex_rows_show_excluded_in_the_model_view() {
    let row = json!({
        "kind": "worker", "at": "2026-11-05T10:00:00Z", "worker_id": "w", "harness": "codex",
        "model": "gpt-5", "session_id": "s", "cost_usd": 0.4, "input_tokens": 10,
        "output_tokens": 5, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0,
    });
    let out = view_of(&jsonl(&[row]));
    let codex = out
        .lines()
        .find(|line| line.starts_with("| codex"))
        .unwrap();
    assert!(codex.ends_with("| excluded | excluded |"), "{codex}");
}
#[test]
fn agy_builtin_prices_never_price_usage() {
    let mut line = worker("w1", "s1", "claude-opus-5-5");
    line["harness"] = json!("agy");
    let usage = jsonl(&[line]);
    let built_in = rows_of(&usage);
    let usd = find(&built_in, "agy", "claude-opus-5-5").usd;
    assert!(usd.known.is_none() && usd.missing);
}

#[test]
fn agy_override_never_prices_usage() {
    let mut line = worker("w1", "s1", "claude-opus-5-5");
    line["harness"] = json!("agy");
    let usage = jsonl(&[line]);
    let overrides = BTreeMap::from([(
        "claude-opus-5-5".to_string(),
        PriceOverride {
            input: 100.0,
            output: Some(100.0),
            ..Default::default()
        },
    )]);
    let rows = with_pricing(&overrides, |pricing| cost_rows(&usage, None, pricing));
    let usd = find(&rows, "agy", "claude-opus-5-5").usd;
    assert!(usd.known.is_none() && usd.missing);
}

fn gemini_worker(harness: &str, model: &str) -> Value {
    json!({
        "kind": "worker", "worker_id": "w1", "harness": harness, "model": model,
        "session_id": "s1", "cost_usd": null, "long_prompt": false,
        "input_tokens": 1_000_000, "cache_read_input_tokens": 1_000_000,
        "cache_creation_input_tokens": 0, "output_tokens": 1_000_000,
        "reasoning_tokens": 400_000,
    })
}

#[test]
fn gemini_worker_rows_show_a_list_price_estimate() {
    for (model, expected) in [
        ("gemini-4-neon", "~18.15"),
        ("gemini-4-neon-low", "~18.15"),
        ("gemini-4-neon-medium", "~18.15"),
        ("gemini-4-neon-high", "~18.15"),
        ("gemini-4-hydrogen", "~9.07"),
        ("gemini-4-hydrogen-low", "~9.07"),
        ("gemini-4-hydrogen-medium", "~9.07"),
        ("gemini-4-argon-high", "~24.20"),
        ("gemini-4-carbon-high", "~24.20"),
        ("gemini-3.8-flash-low", "~4.58"),
    ] {
        for harness in ["agy", "fx"] {
            let rows = rows_of(&jsonl(&[gemini_worker(harness, model)]));
            let usd = find(&rows, harness, model).usd;
            assert_eq!(usd.text(), expected, "{harness} {model}");
        }
    }
}

#[test]
fn gemini_flash_prices_by_recorded_utc_date() {
    let model = "gemini-3.8-flash-low";
    let mut flash = gemini_worker("agy", model);
    flash["cache_read_input_tokens"] = json!(2_000_000);
    flash["output_tokens"] = json!(3_000_000);
    let at = |date| {
        let mut row = flash.clone();
        row["at"] = json!(date);
        row
    };
    let before = at("2026-12-31T23:59:59.999999999Z");
    let after = at("2027-01-01T00:00:00Z");
    for (row, expected) in [
        (before.clone(), 12.15),
        (after.clone(), 24.30),
        (at("2026-12-31T20:00:00-04:00"), 24.30),
        (flash.clone(), 12.15),
        (at("invalid-date"), 12.15),
    ] {
        let line = serde_json::from_value::<UsageLine>(row).unwrap();
        let usd = with_pricing(&BTreeMap::new(), |pricing| list_price_usd(&line, pricing));
        assert!(
            usd.is_some_and(|cost| (cost - expected).abs() < 1e-9),
            "at {:?}: expected {expected}, got {usd:?}",
            line.at
        );
    }

    let usage = jsonl(&[before, after]);
    assert!(close(find(&rows_of(&usage), "agy", model).usd, 36.45));
    let overrides = BTreeMap::from([(
        model.to_string(),
        PriceOverride {
            input: 2.0,
            cache_read: Some(0.25),
            output: Some(4.0),
            ..Default::default()
        },
    )]);
    let rows = with_pricing(&overrides, |pricing| cost_rows(&usage, None, pricing));
    assert!(close(find(&rows, "agy", model).usd, 29.0));

    let gemini_four = "gemini-4-neon-high";
    let mut row = gemini_worker("agy", gemini_four);
    row["at"] = json!("2027-01-12T00:00:00Z");
    let rows = rows_of(&jsonl(&[row.clone()]));
    assert!(close(find(&rows, "agy", gemini_four).usd, 18.15));
    row["cache_creation_input_tokens"] = json!(1);
    let rows = rows_of(&jsonl(&[row]));
    assert_eq!(find(&rows, "agy", gemini_four).usd.text(), "no price");
}

#[test]
fn an_unlisted_gemini_model_shows_no_price() {
    for model in ["gemini-4-neon-unknown", "gemini-9-high", "gemini-4"] {
        let rows = rows_of(&jsonl(&[gemini_worker("agy", model)]));
        assert_eq!(find(&rows, "agy", model).usd.text(), "no price", "{model}");
    }
}

#[test]
fn a_gemini_row_with_cache_writes_shows_no_price() {
    let mut line = gemini_worker("agy", "gemini-4-neon-high");
    line["cache_creation_input_tokens"] = json!(1);
    let rows = rows_of(&jsonl(&[line]));
    let usd = find(&rows, "agy", "gemini-4-neon-high").usd;
    assert_eq!(usd.text(), "no price");
}
