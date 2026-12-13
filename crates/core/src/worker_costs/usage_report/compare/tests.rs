use super::*;
use crate::wire::price::PriceOverride;
use crate::wire::provider::{provider, ProviderId};
use crate::wire::view::Pricing;
use crate::worker::TicketKeys;
use crate::worker_costs::usage_report::{parse, Filter};
use std::collections::BTreeMap;

fn shown(usage: &str, filter: &Filter, overrides: &BTreeMap<String, PriceOverride>) -> String {
    let ledger = parse(usage, &[], &TicketKeys::default());
    let provider = provider(ProviderId::Anthropic);
    let pricing = Pricing {
        provider: provider.as_ref(),
        overrides,
    };
    compare(&ledger, filter, &pricing)
}

#[test]
fn compare_splits_resets_before_filters_and_counts_missing_values() {
    let rows = [
        r#"{"kind":"turn","at":"2026-11-05T10:00:00Z","run":"r","harness":"agy","model":"x","process_turn":1,"input_tokens":1,"output_tokens":1,"reasoning_tokens":1}"#,
        r#"{"kind":"turn","at":"2026-11-05T10:01:00Z","run":"r","harness":"agy","model":"x","process_turn":2,"input_tokens":2,"output_tokens":1}"#,
        r#"{"kind":"turn","at":"2026-11-05T10:02:00Z","run":"r","harness":"agy","model":"x","process_turn":3,"input_tokens":4,"output_tokens":1,"reasoning_tokens":2}"#,
        r#"{"kind":"turn","at":"2026-11-05T10:03:00Z","run":"r","harness":"agy","model":"x","process_turn":1,"input_tokens":1,"output_tokens":1,"reasoning_tokens":1}"#,
        r#"{"kind":"turn","at":"2026-11-05T10:04:00Z","run":"r","harness":"agy","model":"x","process_turn":2,"input_tokens":12,"output_tokens":1,"reasoning_tokens":1}"#,
    ];
    let text = shown(&rows.join("\n"), &Filter::default(), &BTreeMap::new());
    assert!(
        text.contains("warm turn input: 3/3 mean 6.00 median 4.00"),
        "{text}"
    );
    assert!(
        text.contains("warm process input: 2/2 mean 9.00 median 9.00"),
        "{text}"
    );
    assert!(text.contains("warm turn thinking: 1/3"), "{text}");
}

#[test]
fn invalid_segments_and_filtered_segments_only_contribute_turns() {
    let mut rows = Vec::new();
    for (run, turn, minute, model) in [
        (Some("gap"), Some(1), 0, "a"),
        (Some("gap"), Some(3), 1, "a"),
        (Some("cut"), Some(2), 2, "a"),
        (None, Some(1), 3, "a"),
        (Some("unknown"), None, 4, "a"),
        (Some("filtered"), Some(1), 5, "b"),
        (Some("filtered"), Some(2), 6, "a"),
    ] {
        rows.push(serde_json::json!({"kind":"turn", "at":format!("2026-11-05T10:{minute:02}:00Z"), "run":run, "harness":"fx", "model":model, "process_turn":turn, "input_tokens":0, "output_tokens":1, "reasoning_tokens":2}).to_string());
    }
    let filter = Filter {
        model: Some("a".into()),
        ..Filter::default()
    };
    let text = shown(&rows.join("\n"), &filter, &BTreeMap::new());
    assert!(
        text.contains("turns omitted from process statistics: 6"),
        "{text}"
    );
    assert!(text.contains("unknown turn input: 1/1"), "{text}");
    assert!(text.contains("all process input: 0/0"), "{text}");
    assert!(text.contains("all turn read %: 0/6"), "{text}");
    assert!(text.contains("all turn thinking: 0/6"), "{text}");
    assert!(text.contains("all no price: 6 turns"), "{text}");
}

#[test]
fn process_metrics_require_complete_prices_use_sum_ratios_and_skip_pings() {
    let usage = r#"{"kind":"turn","at":"2026-11-05T10:00:00Z","run":"r","harness":"agy","model":"gemini-4-neon-high","process_turn":1,"input_tokens":1000000,"cache_read_input_tokens":1000000,"output_tokens":1000000}
{"kind":"turn","at":"2026-11-05T10:01:00Z","run":"r","harness":"agy","model":"gemini-4-neon-high","process_turn":2,"input_tokens":9000000,"cache_creation_input_tokens":1000000,"output_tokens":1000000}
{"kind":"ping","at":"2026-11-05T10:02:00Z","run":"r","harness":"agy","model":"gemini-4-neon-high","process_turn":3,"input_tokens":100000000}"#;
    let overrides = BTreeMap::from([(
        "gemini-4-neon".into(),
        PriceOverride {
            input: 2.0,
            cache_read: Some(1.0),
            output: Some(4.0),
            ..Default::default()
        },
    )]);
    let text = shown(usage, &Filter::default(), &overrides);
    for expected in [
        "all turn estimated USD: 1/2 mean 7.00000000",
        "all process estimated USD: 0/1",
        "all turn read %: 2/2 mean 25.00",
        "all process read %: 1/1 mean 8.33",
        "all no price: 1 turns",
        "model gemini-4-neon-high: 2 turns",
    ] {
        assert!(text.contains(expected), "{text}");
    }
    assert!(!text.contains("unknown turn"), "{text}");
}
