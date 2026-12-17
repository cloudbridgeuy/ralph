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
        json!({"action":"spawn","id":"w1","harness":"codex","model":"m1","phase":"build","task":"Fix the build","ticket":"GUZ-2088","target":{"mode":"lane","repo":"ralph","lane":"w1"}})
    );
    assert_eq!(
        serde_json::to_value(&close).unwrap()["call"],
        json!({"action":"close","id":"w1","mode":"abandon"})
    );
}

#[test]
fn worker_call_json_rejects_invalid_fields() {
    let spawn = json!({"type":"tool_invocation","tool_name":"mcp__ralph-chat__spawn_worker","invocation_type":"worker","call":{"action":"spawn","id":"w1","harness":"claude","model":null,"phase":null,"task":"Fix build","ticket":null,"target":{"mode":"auto","repo":null}}});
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
        ("target", json!({"mode":"lane","repo":"x"})),
        ("target", json!({"mode":"auto","lane":"x"})),
        ("target", json!({"mode":"auto","repo":"x".repeat(121)})),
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

fn worker_lines(lines: &[Value]) -> (Vec<Value>, String) {
    let mut processor = StreamProcessor::with_options(false, true);
    for line in lines {
        processor.process_line(&line.to_string());
    }
    let blocks = processor.output_blocks();
    let shown = blocks
        .iter()
        .map(|b| render_block(&processor.render_context(), b, None))
        .collect();
    (
        blocks
            .iter()
            .map(|b| serde_json::to_value(b).unwrap())
            .collect(),
        shown,
    )
}

fn call(id: &str, name: &str, input: Value) -> Value {
    json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":id,"name":format!("mcp__ralph-chat__{name}"),"input":input}]}})
}

fn result(id: &str, content: Value, is_error: bool) -> Value {
    json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":id,"content":content,"is_error":is_error}]}})
}

#[test]
fn reversed_worker_results_keep_ids() {
    let (blocks, shown) = worker_lines(&[
        call("a", "spawn_worker", json!({"id":"w1","task":"Build"})),
        call("b", "close_worker", json!({"id":"w2"})),
        result("b", json!("Closed worker w2: removed its worktree."), false),
        result(
            "a",
            json!("Worker w1 started in /repo on branch worker/w1."),
            false,
        ),
    ]);
    assert_eq!(
        blocks[2],
        json!({"type":"tool_result","tool_name":"mcp__ralph-chat__close_worker","is_error":false,"result_type":"worker","reply":{"op":"close","id":"w2","content":"Closed worker w2: removed its worktree."}})
    );
    assert_eq!(blocks[3]["reply"]["op"], "spawn");
    assert_eq!(blocks[3]["reply"]["id"], "w1");
    assert!(shown.contains("OK worker w2 closed"), "{shown}");
    assert!(shown.contains("OK worker w1 started"), "{shown}");
}

#[test]
fn worker_errors_keep_refusal_and_warnings() {
    for (name, text, label) in [
        (
            "close_worker",
            "Worker w1 has uncommitted changes. Merge first.",
            "ERR close worker w1",
        ),
        (
            "spawn_worker",
            "Worker w1 started in /repo. Warning: launch failed.",
            "ERR spawn worker w1",
        ),
    ] {
        let (blocks, shown) = worker_lines(&[
            call("a", name, json!({"id":"w1","task":"Build"})),
            result("a", json!(text), true),
        ]);
        assert_eq!(blocks[1]["is_error"], true);
        assert_eq!(blocks[1]["reply"]["content"], text);
        assert!(shown.contains(label) && shown.contains(text), "{shown}");
    }
    let (_, shown) = worker_lines(&[
        call("a", "spawn_worker", json!({"id":"w1","task":"Build"})),
        result(
            "a",
            json!("Worker w1 started in /repo. Warning: retry."),
            false,
        ),
    ]);
    assert!(shown.contains("Warning: retry."), "{shown}");
}

#[test]
fn worker_empty_invalid_and_unmatched_results() {
    let (blocks, shown) = worker_lines(&[
        call("a", "close_worker", json!({"id":"bad id"})),
        result("a", json!("refused"), true),
        call("b", "close_worker", json!({"id":"w2"})),
        result("b", json!(""), false),
        result("unknown", json!("orphan"), false),
    ]);
    assert_eq!(blocks[1]["reply"]["id"], Value::Null);
    assert_eq!(blocks[1]["reply"]["op"], "close");
    assert!(shown.contains("(no output)"), "{shown}");
    assert_eq!(blocks[4]["tool_name"], "Unknown");
    assert_eq!(blocks[4]["result_type"], "default");
}

#[test]
fn worker_success_requires_exact_prefix_and_detail() {
    for text in [
        "Worker w2 started in /repo",
        "Worker w1 started in ",
        "arbitrary output",
    ] {
        let (_, shown) = worker_lines(&[
            call("a", "spawn_worker", json!({"id":"w1","task":"Build"})),
            result("a", json!(text), false),
        ]);
        assert!(!shown.contains("OK worker"), "{shown}");
        assert!(shown.contains(text.trim()), "{shown}");
    }
    let (_, shown) = worker_lines(&[
        call("a", "close_worker", json!({"id":"w1"})),
        result("a", json!("bad\u{1b}[31mreason"), true),
    ]);
    assert!(!shown.contains('\u{1b}'), "{shown:?}");
}

#[test]
fn narrow_worker_output_keeps_abandon_and_warning_tail() {
    use crate::frame::{display_width, strip_ansi};
    use crate::render::{RenderContext, Viewport};
    for terminal in [false, true] {
        for width in 32..=100 {
            let mut processor = StreamProcessor::with_options(terminal, true);
            for line in [
                call("a", "close_worker", json!({"id":"GUZ-2088","abandon":true})),
                result(
                    "a",
                    json!(format!(
                        "Closed worker GUZ-2088: start {} Warning: tail",
                        "界".repeat(160)
                    )),
                    false,
                ),
                call(
                    "b",
                    "spawn_worker",
                    json!({"id":"w2","task":format!("first {}", "界".repeat(120)),"repo":"/long/path/with/a/long/name","lane":"feature-long-name"}),
                ),
            ] {
                processor.process_line(&line.to_string());
            }
            let mut ctx = RenderContext::new(&processor.renderer.code_highlighter, terminal)
                .with_tools(processor.renderer.tool_colors)
                .with_viewport(Viewport::fixed(width, 24));
            ctx.width = usize::from(width);
            let shown: String = processor
                .output_blocks()
                .iter()
                .map(|b| {
                    let rendered = render_block(&ctx, b, None);
                    assert!(strip_ansi(&rendered).lines().count() <= 5, "{rendered:?}");
                    rendered
                })
                .collect();
            let plain = strip_ansi(&shown);
            for part in ["[ABANDON] GUZ-2088", "start", "Warning: tail", "…", "first"] {
                assert!(plain.contains(part), "{part:?}: {plain:?}");
            }
            for line in plain.lines() {
                assert!(display_width(line) <= width as usize, "{line:?}");
            }
        }
    }
}

#[test]
fn megabyte_worker_error_keeps_bounded_details_and_tail() {
    use crate::frame::strip_ansi;
    let block: OutputBlock = serde_json::from_value(json!({"type":"tool_result","tool_name":"mcp__ralph-chat__close_worker","is_error":true,"result_type":"worker","reply":{"op":"close","id":"w1","content":format!("first {} Warning: tail", "x".repeat(1_048_576))}})).unwrap();
    let processor = StreamProcessor::with_options(false, true);
    let mut ctx = processor.render_context();
    ctx.width = 32;
    let rendered = render_block(&ctx, &block, None);
    let shown = strip_ansi(&rendered);
    assert!(
        shown.contains("first") && shown.contains("Warning: tail"),
        "{shown:?}"
    );
    assert!(shown.lines().count() <= 5 && shown.len() < 256, "{shown:?}");
}

#[test]
fn worker_output_fits_tiny_widths() {
    use crate::frame::{display_width, strip_ansi};
    let block = invocation(
        "mcp__ralph-chat__spawn_worker",
        json!({"id":"w1","task":"界界"}),
    );
    let processor = StreamProcessor::with_options(false, true);
    for width in 0..=2 {
        let mut ctx = processor.render_context();
        ctx.width = width;
        let shown = render_block(&ctx, &block, None);
        assert!(
            strip_ansi(&shown)
                .lines()
                .all(|line| display_width(line) <= width),
            "{shown:?}"
        );
    }
}

#[test]
fn a_remote_preview_keeps_the_requested_target() {
    for (args, expected) in [
        (json!({}), json!({"mode":"auto","repo":null})),
        (
            json!({"in_place":true}),
            json!({"mode":"in_place","dir":null}),
        ),
        (
            json!({"in_place":true,"repo":"sub"}),
            json!({"mode":"in_place","dir":"sub"}),
        ),
        (json!({"repo":"r"}), json!({"mode":"auto","repo":"r"})),
        (
            json!({"lane":"feat"}),
            json!({"mode":"lane","repo":null,"lane":"feat"}),
        ),
    ] {
        let mut input = json!({"id":"w","task":"read"});
        input
            .as_object_mut()
            .unwrap()
            .extend(args.as_object().unwrap().clone());
        let block = invocation("mcp__ralph-chat__spawn_worker", input);
        let mut json = serde_json::to_value(&block).unwrap();
        assert_eq!(json["call"]["target"], expected);
        if expected["mode"] == "in_place" {
            let processor = StreamProcessor::with_options(false, true);
            let shown = render_block(&processor.render_context(), &block, None);
            assert!(shown.contains("in place"), "{shown}");
            if let Some(dir) = expected["dir"].as_str() {
                assert!(shown.contains(dir), "{shown}");
            }
        }
        let decoded: OutputBlock = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), json);
        json["call"]["target"]["extra"] = true.into();
        assert!(serde_json::from_value::<OutputBlock>(json).is_err());
    }
}
