use ralph_core::stream::{blocks::OutputBlock, ToolName};
use serde_json::{json, Value};

use crate::stream_processor::render_block::render_block;
use crate::stream_processor::StreamProcessor;

fn invocation(tool: &str, input: Value) -> OutputBlock {
    let mut processor = StreamProcessor::with_options(false, true);
    let line = json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"c1","name":tool,"input":input}]}});
    processor.process_line(&line.to_string());
    processor.output_blocks()[0].clone()
}

#[test]
fn worker_calls_show_task_and_abandon() {
    let spawn = invocation(
        "mcp__ralph-chat__spawn_worker",
        json!({"id":"w1","task":"Fix the build","harness":"codex","phase":"build","model":"m1","ticket":"GUZ-2088","repo":"ralph","lane":"w1"}),
    );
    let close = invocation(
        "mcp__ralph-chat__close_worker",
        json!({"id":"w1","abandon":true}),
    );
    let processor = StreamProcessor::with_options(false, true);
    let shown = format!(
        "{}{}",
        render_block(&processor.render_context(), &spawn, None),
        render_block(&processor.render_context(), &close, None)
    );
    for part in [
        "Spawn worker",
        "w1",
        "codex",
        "build",
        "m1",
        "Fix the build",
        "GUZ-2088",
        "ralph",
        "[ABANDON]",
    ] {
        assert!(shown.contains(part), "{part:?} missing from {shown:?}");
    }
    let value = serde_json::to_value(&spawn).unwrap();
    assert_eq!(value["invocation_type"], "worker");
    assert_eq!(
        value["call"],
        json!({"action":"spawn","id":"w1","harness":"codex","model":"m1","phase":"build","task":"Fix the build","ticket":"GUZ-2088","repo":"ralph","lane":"w1"})
    );
    assert_eq!(
        serde_json::to_value(&close).unwrap()["call"],
        json!({"action":"close","id":"w1","mode":"abandon"})
    );
}

#[test]
fn worker_call_json_rejects_invalid_fields() {
    let spawn = json!({"type":"tool_invocation","tool_name":"mcp__ralph-chat__spawn_worker","invocation_type":"worker","call":{"action":"spawn","id":"w1","harness":"claude","model":null,"phase":null,"task":"Fix build","ticket":null,"repo":null,"lane":null}});
    let close = json!({"type":"tool_invocation","tool_name":"mcp__ralph-chat__close_worker","invocation_type":"worker","call":{"action":"close","id":"w1","mode":"normal"}});
    for value in [&spawn, &close] {
        let block: OutputBlock = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(block).unwrap(), *value);
    }
    for (field, invalid) in [
        ("id", json!("bad id")),
        ("model", json!("")),
        ("model", json!("m\u{1b}[1m")),
        ("phase", json!("bad")),
        ("harness", json!("bad")),
        ("ticket", json!("bad ticket")),
        ("task", json!("")),
        ("task", json!("a\nb")),
        ("task", json!("x".repeat(121))),
        ("action", json!("bad")),
        ("extra", json!(true)),
    ] {
        let mut value = spawn.clone();
        value["call"][field] = invalid;
        assert!(
            serde_json::from_value::<OutputBlock>(value).is_err(),
            "{field}"
        );
    }
    let mut value = close;
    value["call"]["mode"] = json!("bad");
    assert!(serde_json::from_value::<OutputBlock>(value).is_err());
}

#[test]
fn worker_model_projection_matches_wire_validation() {
    for (harness, model, action) in [
        ("claude", "m\u{1b}[1m", "invalid"),
        ("opencode", "openai/m\u{1b}[1m", "invalid"),
        ("opencode", "openai/my model", "spawn"),
    ] {
        let block = invocation(
            "mcp__ralph-chat__spawn_worker",
            json!({"id":"w1","task":"Build","harness":harness,"model":model}),
        );
        let value = serde_json::to_value(&block).unwrap();
        assert_eq!(value["call"]["action"], action);
        let decoded: OutputBlock = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), value);
    }
}

#[test]
fn worker_call_defaults_and_invalid_input() {
    let spawn = invocation(
        "mcp__ralph-chat__spawn_worker",
        json!({"id":"w1","task":"Build"}),
    );
    let close = invocation("mcp__ralph-chat__close_worker", json!({"id":"w1"}));
    assert_eq!(
        serde_json::to_value(spawn).unwrap()["call"]["harness"],
        "claude"
    );
    assert_eq!(
        serde_json::to_value(close).unwrap()["call"]["mode"],
        "normal"
    );
    let invalid = invocation(
        "mcp__ralph-chat__spawn_worker",
        json!({"id":"bad id","task":"secret"}),
    );
    let value = serde_json::to_value(invalid).unwrap();
    assert_eq!(value["call"], json!({"action":"invalid","op":"spawn"}));
    assert!(!value.to_string().contains("secret"));
    let other = invocation(
        "mcp__other__spawn_worker",
        json!({"id":"w1","task":"Build"}),
    );
    assert_eq!(
        serde_json::to_value(other).unwrap()["invocation_type"],
        "default"
    );
}

#[test]
fn acp_worker_names_equal_claude() {
    for tool in ["spawn_worker", "close_worker"] {
        assert_eq!(
            ToolName::from_acp(&format!("mcp_ralph-chat_{tool}")),
            ToolName::parse_wire(&format!("mcp__ralph-chat__{tool}"))
        );
    }
}
