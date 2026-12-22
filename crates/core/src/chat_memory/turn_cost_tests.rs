use super::*;
use crate::chat_backend::CLAUDE;
use crate::stream::ModelName;
use crate::wire::price::PriceOverride;
use crate::wire::provider::{provider, ProviderId};
use serde_json::Value;
use std::collections::BTreeMap;

fn row(kind: CallSite, total: f64) -> LedgerRow {
    usage_record(
        kind,
        "t".into(),
        &IterationCosts {
            cost_usd: Some(total),
            duration_ms: None,
            usage: Some(crate::stream::Usage::default()),
            context_tokens: None,
            terminal_reason: None,
            model_usage: Default::default(),
        },
        &IterationMetadata::new(),
        &CLAUDE,
    )
    .unwrap()
}

fn json(row: LedgerRow) -> Value {
    serde_json::to_value(row).unwrap()
}

#[test]
fn an_unmarked_row_keeps_its_cost_and_has_no_ledger_version() {
    let value = json(row(CallSite::Ping, 2.0));
    assert_eq!(value["cost_usd"], 2.0);
    assert!(value.get("ledger_v").is_none());
}

#[test]
fn a_turn_row_stores_its_own_cost_and_ledger_version_two() {
    let value = json(row(CallSite::Ping, 2.0).with_turn_cost(Some(1.5)));
    assert_eq!(value["cost_usd"], 0.5);
    assert_eq!(value["ledger_v"], 2);
}

#[test]
fn the_first_turn_of_a_process_keeps_its_whole_total() {
    let value = json(row(CallSite::Ping, 0.58).with_turn_cost(Some(0.0)));
    assert_eq!(value["cost_usd"], 0.58);
    assert_eq!(value["ledger_v"], 2);
}

#[test]
fn an_unknown_running_total_stores_no_cost_but_the_marker() {
    let value = json(row(CallSite::Ping, 2.0).with_turn_cost(None));
    assert!(value["cost_usd"].is_null());
    assert_eq!(value["ledger_v"], 2);
}

#[test]
fn a_row_without_a_total_stays_without_a_cost() {
    let mut bare = row(CallSite::Ping, 2.0);
    bare.cost_usd = None;
    let value = json(bare.with_turn_cost(Some(1.0)));
    assert!(value["cost_usd"].is_null());
    assert_eq!(value["ledger_v"], 2);
}

fn priced_row(model: &str, overrides: &BTreeMap<String, PriceOverride>) -> Value {
    let provider = provider(ProviderId::Anthropic);
    let metadata = IterationMetadata {
        model: ModelName::parse(model),
        ..IterationMetadata::new()
    };
    let costs = IterationCosts {
        cost_usd: Some(99.0),
        duration_ms: None,
        usage: Some(crate::stream::Usage {
            input_tokens: 1_000_000,
            output_tokens: 100_000,
            ..Default::default()
        }),
        context_tokens: None,
        terminal_reason: None,
        model_usage: Default::default(),
    };
    let record = usage_record(CallSite::Ping, "t".into(), &costs, &metadata, &CLAUDE).unwrap();
    json(record.with_list_price(&Pricing {
        provider: provider.as_ref(),
        overrides,
    }))
}

fn two_dollar_input() -> BTreeMap<String, PriceOverride> {
    BTreeMap::from([(
        "claude-opus-5-5".to_string(),
        PriceOverride {
            input: 2.0,
            output: Some(10.0),
            ..PriceOverride::default()
        },
    )])
}

#[test]
fn a_priced_turn_row_carries_list_price_not_the_harness_cost() {
    let value = priced_row("claude-opus-5-5", &two_dollar_input());
    assert_eq!(value["cost_usd"], 3.0);
}

#[test]
fn an_unpriced_turn_row_carries_no_cost() {
    let value = priced_row("mystery-model-1", &BTreeMap::new());
    assert!(value.get("cost_usd").is_none_or(Value::is_null));
}

#[test]
fn opus_5_6_turn_records_list_price() {
    let value = priced_row("claude-opus-5-6", &BTreeMap::new());
    assert_eq!(value["cost_usd"], 6.0);
}
