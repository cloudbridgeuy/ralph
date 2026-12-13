use ralph_core::stream::blocks::ToolInvocationBlock;
use ralph_core::stream::{ContentBlock, StreamEvent};
use ralph_core::worker::{AgyEvent, AgyStream};
use serde_json::{json, Value};

use crate::stream_processor::render_block::render_block;
use crate::stream_processor::StreamProcessor;

fn show(lines: &[Value]) -> String {
    let mut processor = StreamProcessor::with_options(false, true);
    for line in lines {
        processor.process_line(&line.to_string());
    }
    processor
        .output_blocks()
        .iter()
        .map(|block| render_block(&processor.render_context(), block, None))
        .collect()
}

fn call(tool: &str) -> Value {
    named_call(&format!("mcp__ralph-chat__{tool}"), json!({}))
}

fn named_call(name: &str, input: Value) -> Value {
    json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"call1","name":name,"input":input}]}})
}

fn result(id: &str, content: Value, is_error: bool) -> Value {
    json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":id,"content":content,"is_error":is_error}]}})
}

#[test]
fn captured_workers_completion_has_no_payload() {
    let updates = [
        json!({"sessionUpdate":"tool_call","toolCallId":"call1","name":"mcp_ralph-chat_workers","args":{"toolSummary":"<string>"},"status":"in_progress","kind":"other","title":"<string>","rawInput":{"toolSummary":"<string>"}}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"call1","name":"mcp_ralph-chat_workers","args":{"toolSummary":"<string>"},"status":"pending","kind":"other","title":"<string>","rawInput":{"toolSummary":"<string>"}}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"call1","name":"mcp_ralph-chat_workers","args":{"toolSummary":"<string>"},"status":"in_progress","kind":"other","title":"<string>","rawInput":{"toolSummary":"<string>"}}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"call1","name":"mcp_ralph-chat_workers","args":{"toolSummary":"<string>"},"status":"completed","kind":"other","title":"<string>","rawInput":{"toolSummary":"<string>"}}),
    ];
    let mut stream = AgyStream::default();
    let events: Vec<_> = updates
        .iter()
        .flat_map(|update| stream.events(&AgyEvent::Update(update)))
        .collect();
    let [StreamEvent::Assistant(call), StreamEvent::User(result)] = events.as_slice() else {
        panic!("unexpected events: {events:?}");
    };
    assert!(
        matches!(call.message.content.as_slice(), [ContentBlock::ToolUse { id, name, .. }] if id.as_str() == "call1" && name.is_mcp("ralph-chat", "workers"))
    );
    let [result] = result.message.content.as_slice() else {
        panic!("unexpected results");
    };
    assert_eq!(
        result.tool_use_id.as_ref().map(|id| id.as_str()),
        Some("call1")
    );
    assert!(!result.is_error());
    assert_eq!(result.output(), None);
}

#[test]
fn missing_chat_result_names_only_the_operation() {
    for (tool, is_error, expected) in [
        ("workers", false, "OK Workers"),
        ("stage_add", false, "OK Stage add"),
        ("workers", true, "ERR Workers"),
        ("stage_add", true, "ERR Stage add"),
    ] {
        let shown = show(&[call(tool), result("call1", Value::Null, is_error)]);
        assert!(shown.contains(expected), "{shown:?}");
        assert!(!shown.contains("(no output)"), "{shown:?}");
    }
}

#[test]
fn sparse_chat_detail_survives_and_unmatched_results_stay_generic() {
    let shown = show(&[
        call("workers"),
        result("call1", json!("sparse detail"), false),
    ]);
    assert!(shown.contains("sparse detail"), "{shown:?}");
    let shown = show(&[result("missing", json!("unmatched detail"), false)]);
    assert!(shown.contains("unmatched detail"), "{shown:?}");
    assert!(!shown.contains("OK Workers"), "{shown:?}");
}

#[test]
fn stage_shows_text_and_ref() {
    for kind in ["decision", "owed", "followup"] {
        let shown = show(&[named_call(
            "mcp__ralph-chat__stage_add",
            json!({"kind":kind, "text":"Check build", "ref":"GUZ-2083", "extra":"hidden extra"}),
        )]);
        assert!(shown.contains(&format!("Stage {kind}")), "{shown:?}");
        assert!(
            shown.contains("GUZ-2083") && shown.contains("Check build"),
            "{shown:?}"
        );
        assert!(
            !shown.contains("mcp__ralph-chat__stage_add") && !shown.contains("hidden extra"),
            "{shown:?}"
        );
    }
}

#[test]
fn workers_ignore_extra_arguments() {
    let shown = show(&[named_call(
        "mcp__ralph-chat__workers",
        json!({"toolSummary":"Check live status", "secret":"must not appear"}),
    )]);
    assert!(
        shown.contains("Workers") && shown.contains("Check live status"),
        "{shown:?}"
    );
    assert!(
        !shown.contains("must not appear") && !shown.contains("mcp__ralph-chat__workers"),
        "{shown:?}"
    );
}

#[test]
fn invalid_stage_input_does_not_show_raw_values() {
    for input in [
        json!({"kind":"unknown", "text":"secret"}),
        json!({"kind":"decision", "text":""}),
        json!({"kind":"owed", "text":"secret\nvalue"}),
    ] {
        let shown = show(&[named_call("mcp__ralph-chat__stage_add", input)]);
        assert!(shown.contains("Stage add (invalid input)"), "{shown:?}");
        assert!(
            !shown.contains("secret") && !shown.contains("unknown"),
            "{shown:?}"
        );
    }
}

#[test]
fn workers_purpose_is_sanitized_and_bounded() {
    let purpose = format!("start\u{1b}[31m{}", "x".repeat(200));
    let shown = show(&[named_call(
        "mcp__ralph-chat__workers",
        json!({"toolSummary":purpose}),
    )]);
    assert!(
        shown.contains("Workers") && shown.contains("start"),
        "{shown:?}"
    );
    assert!(
        !shown.contains('\u{1b}') && !shown.contains(&"x".repeat(121)),
        "{shown:?}"
    );
}

#[test]
fn chat_calls_reject_invalid_wire_previews() {
    let valid = json!({"tool_name":"mcp__ralph-chat__workers", "invocation_type":"chat_tool", "call":{"action":"workers", "purpose":"status"}});
    assert!(serde_json::from_value::<ToolInvocationBlock>(valid.clone()).is_ok());
    for purpose in [json!("bad\ntext"), json!("x".repeat(121))] {
        let mut invalid = valid.clone();
        invalid["call"]["purpose"] = purpose;
        assert!(serde_json::from_value::<ToolInvocationBlock>(invalid).is_err());
    }
    let mut extra = valid;
    extra["call"]["extra"] = json!(true);
    assert!(serde_json::from_value::<ToolInvocationBlock>(extra).is_err());
}

#[test]
fn similar_names_and_other_servers_stay_generic() {
    for name in [
        "mcp__other__workers",
        "mcp__ralph-chat__workers_extra",
        "mcp__ralph-chat__stage_done",
        "mcp__other__stage_add",
    ] {
        let shown = show(&[named_call(name, json!({}))]);
        assert!(shown.contains(name), "{shown:?}");
    }
}

#[test]
fn reversed_replies_keep_their_operations() {
    let calls = json!({"type":"assistant","message":{"content":[
        {"type":"tool_use","id":"workers","name":"mcp__ralph-chat__workers","input":{}},
        {"type":"tool_use","id":"stage","name":"mcp__ralph-chat__stage_add","input":{"kind":"owed","text":"Check"}}
    ]}});
    let shown = show(&[
        calls,
        result("stage", json!("s4 added"), false),
        result("workers", json!("no workers"), false),
    ]);
    assert!(shown.contains("OK Stage s4 added"), "{shown:?}");
    assert!(shown.contains("OK No workers"), "{shown:?}");
}

#[test]
fn canonical_stage_number_is_required() {
    let shown = show(&[
        call("stage_add"),
        result("call1", json!("s42 added"), false),
    ]);
    assert!(shown.contains("OK Stage s42 added"), "{shown:?}");
    for text in [
        "s0 added",
        "s01 added",
        "s+1 added",
        "s1 added ",
        "s184467440737095516160 added",
    ] {
        let shown = show(&[call("stage_add"), result("call1", json!(text), false)]);
        assert!(
            shown.contains("OK Stage add") && shown.contains(text),
            "{shown:?}"
        );
        assert!(!shown.contains("OK Stage s"), "{shown:?}");
    }
}

#[test]
fn errors_never_claim_added_or_empty_roster() {
    for (tool, text, label) in [
        ("stage_add", "s4 added", "ERR Stage add"),
        ("workers", "no workers", "ERR Workers"),
    ] {
        let shown = show(&[call(tool), result("call1", json!(text), true)]);
        assert!(shown.contains(label) && shown.contains(text), "{shown:?}");
        assert!(
            !shown.contains("OK Stage s4") && !shown.contains("OK No workers"),
            "{shown:?}"
        );
    }
}

#[test]
fn malformed_roster_stays_detail() {
    let text = "A claude idle worker/A -\nB unknown idle worker/B ?";
    let shown = show(&[call("workers"), result("call1", json!(text), false)]);
    assert!(
        shown.contains("OK Workers") && shown.contains("B unknown"),
        "{shown:?}"
    );
    assert!(!shown.contains("OK 2 workers"), "{shown:?}");
}
