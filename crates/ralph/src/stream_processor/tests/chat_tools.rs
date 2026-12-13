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
    json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"call1","name":format!("mcp__ralph-chat__{tool}"),"input":{}}]}})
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
