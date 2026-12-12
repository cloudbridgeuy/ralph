use std::path::Path;

use ralph_core::stream::blocks::{
    Files, ImageFile, OutputBlock, StreamCollector, ToolInvocationVariant, ToolResultVariant,
    VerboseToolsConfig,
};
use ralph_core::worker::{AgyEvent, AgyStream};
use serde_json::{json, Value};

use crate::stream_processor::render_block::render_block;
use crate::stream_processor::StreamProcessor;

struct NoFiles;

impl Files for NoFiles {
    fn read_text(&self, _: &Path) -> Option<String> {
        None
    }

    fn exists(&self, _: &Path) -> bool {
        false
    }

    fn image(&self, path: &str) -> ImageFile {
        ImageFile {
            path: path.into(),
            shown: path.into(),
            bytes: None,
        }
    }
}

fn agy(updates: &[Value]) -> Vec<OutputBlock> {
    let mut stream = AgyStream::default();
    let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
    let mut blocks = Vec::new();
    for update in updates {
        for event in stream.events(&AgyEvent::Update(update)) {
            blocks.extend(collector.process_event(event, &NoFiles));
        }
    }
    blocks
}

fn call(name: &str, input: Value) -> Value {
    json!({"sessionUpdate":"tool_call", "toolCallId":"c1", "name":name,
        "title":"Run command", "kind":"other", "rawInput":input})
}

fn update(status: &str, output: Option<&str>) -> Value {
    let mut value = json!({"sessionUpdate":"tool_call_update", "toolCallId":"c1", "status":status});
    if let Some(output) = output {
        value["rawOutput"] = json!({"output":output});
    }
    value
}

#[test]
fn agy_command_uses_shell_for_call_and_result() {
    let blocks = agy(&[
        call(
            "run_command",
            json!({"CommandLine":"echo hello", "toolSummary":"Say hello"}),
        ),
        update("completed", Some("hello")),
    ]);
    assert!(
        matches!(&blocks[0], OutputBlock::ToolInvocation(b) if b.tool_name == "run_command" && matches!(&b.variant, ToolInvocationVariant::Bash { command, description } if command == "echo hello" && description.as_deref() == Some("Say hello")))
    );
    assert!(
        matches!(&blocks[1], OutputBlock::ToolResult(b) if b.tool_name == "run_command" && matches!(&b.variant, ToolResultVariant::Bash { content, .. } if content.as_deref() == Some("hello")))
    );
    let processor = StreamProcessor::with_options(false, true);
    let output: String = blocks
        .iter()
        .map(|b| render_block(&processor.render_context(), b, None))
        .collect();
    assert!(output.contains("> Shell"), "{output}");
    assert!(output.contains("echo hello"), "{output}");
    let result = render_block(&processor.render_context(), &blocks[1], None);
    assert!(result.contains("hello"), "{result}");
}

#[test]
fn agy_catalog_names_match_claude() {
    for tool in ["execute", "find_tools", "call_tool"] {
        let input = json!({"code":"return 1;", "query":"issue", "name":"linear_issue_get"});
        let blocks = agy(&[
            call(&format!("mcp_mcptools_{tool}"), input.clone()),
            update("completed", Some("done")),
        ]);
        let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
        let line = json!({"type":"assistant", "message":{"content":[{"type":"tool_use", "id":"c1", "name":format!("mcp__mcptools__{tool}"), "input":input}]}});
        let mut expected = collector.process_line(&line.to_string(), &NoFiles);
        let line = json!({"type":"user", "message":{"content":[{"type":"tool_result", "tool_use_id":"c1", "content":"done", "is_error":false}]}});
        expected.extend(collector.process_line(&line.to_string(), &NoFiles));
        assert_eq!(blocks, expected, "{tool}");
    }
}

#[test]
fn agy_sparse_failure_keeps_output() {
    let blocks = agy(&[
        call("run_command", json!({"CommandLine":"false"})),
        update("in_progress", Some("failed output")),
        update("failed", None),
    ]);
    assert!(
        matches!(blocks.last(), Some(OutputBlock::ToolResult(b)) if b.is_error && matches!(&b.variant, ToolResultVariant::Default { content } | ToolResultVariant::Bash { content, .. } if content.as_deref() == Some("failed output")))
    );
}

#[test]
fn bad_shell_input_stays_default() {
    for input in [json!({}), json!({"CommandLine":"   "})] {
        let blocks = agy(&[
            call("run_command", input),
            update("completed", Some("done")),
        ]);
        assert!(
            matches!(&blocks[0], OutputBlock::ToolInvocation(b) if matches!(b.variant, ToolInvocationVariant::Default { .. }))
        );
        assert!(
            matches!(&blocks[1], OutputBlock::ToolResult(b) if matches!(b.variant, ToolResultVariant::Default { .. }))
        );
    }
}

#[test]
fn agy_command_falls_back_to_lowercase_fields() {
    let blocks = agy(&[
        call(
            "run_command",
            json!({"CommandLine":" ", "command":" echo one\necho two ", "description":"Run both"}),
        ),
        update("failed", Some("failure detail")),
    ]);
    assert_eq!(
        blocks[0],
        OutputBlock::tool_invocation(
            "run_command",
            ToolInvocationVariant::Bash {
                command: " echo one\necho two ".into(),
                description: Some("Run both".into()),
            }
        )
    );
    assert_eq!(
        blocks[1],
        OutputBlock::tool_result(
            "run_command",
            true,
            ToolResultVariant::Bash {
                content: Some("failure detail".into()),
                truncated: false,
            }
        )
    );
    let processor = StreamProcessor::with_options(false, true);
    let invocation = render_block(&processor.render_context(), &blocks[0], None);
    let result = render_block(&processor.render_context(), &blocks[1], None);
    assert!(invocation.contains("> Shell\n```sh\n"), "{invocation}");
    assert!(result.contains("failure detail"), "{result}");
}

#[test]
fn catalog_calls_keep_targets_when_reversed() {
    let mut second = call(
        "mcp_mcptools_call_tool",
        json!({"name":"second", "allowWrites":"true", "allowSpend":true, "toolSummary":"  Lookup  ", "input":"secret"}),
    );
    second["toolCallId"] = json!("c2");
    let mut second_done = update("failed", Some("bad"));
    second_done["toolCallId"] = json!("c2");
    let blocks = agy(&[
        call(
            "mcp_mcptools_call_tool",
            json!({"name":"first", "allowWrites":true, "input":"secret"}),
        ),
        second,
        second_done,
        update("completed", None),
    ]);
    let values = serde_json::to_value(&blocks).unwrap();
    assert_eq!(values[0]["target"], "first");
    assert_eq!(
        values[0]["permissions"],
        json!({"allow_writes":true,"allow_spend":false})
    );
    assert_eq!(
        values[1]["permissions"],
        json!({"allow_writes":false,"allow_spend":true})
    );
    assert_eq!(values[1]["summary"], "Lookup");
    assert_eq!(values[2]["target"], "second");
    assert_eq!(values[2]["is_error"], true);
    assert_eq!(values[2]["content"], "bad");
    assert_eq!(values[3]["target"], "first");
    assert!(values[3]["content"].is_null());
    assert!(!values.to_string().contains("secret"));
    assert!(ralph_core::stream::blocks::extract_response_text(&blocks).is_none());
    let processor = StreamProcessor::with_options(false, true);
    let shown: String = blocks
        .iter()
        .map(|block| render_block(&processor.render_context(), block, None))
        .collect();
    assert!(
        shown.contains("> Call first [writes]") && shown.contains("> Call second [spend]"),
        "{shown}"
    );
    assert!(
        shown.contains("ERR second") && shown.contains("OK first"),
        "{shown}"
    );
    assert!(!shown.contains("secret"));
}

#[test]
fn malformed_catalog_call_hides_string_input() {
    for input in [
        json!({"input":"secret"}),
        json!({"name":" bad ","input":"secret"}),
    ] {
        let blocks = agy(&[
            call("mcp_mcptools_call_tool", input),
            update("completed", Some("done")),
        ]);
        assert!(
            matches!(&blocks[0], OutputBlock::ToolInvocation(b) if matches!(&b.variant, ToolInvocationVariant::Default { key_argument: None, .. }))
        );
        assert!(!serde_json::to_string(&blocks).unwrap().contains("secret"));
    }
    let blocks = agy(&[
        call("mcp_other_call_tool", json!({"name":"target"})),
        update("completed", Some("done")),
    ]);
    assert!(
        matches!(&blocks[0], OutputBlock::ToolInvocation(b) if matches!(&b.variant, ToolInvocationVariant::Default { .. }))
    );
}

#[test]
fn catalog_summary_is_trimmed_neutralized_and_capped() {
    let blocks = agy(&[call(
        "mcp_mcptools_call_tool",
        json!({"name":"target", "toolSummary":format!("  a\u{1b}{}  ", "x".repeat(120))}),
    )]);
    let value = serde_json::to_value(&blocks[0]).unwrap();
    let summary = value["summary"].as_str().unwrap();
    assert_eq!(summary.chars().count(), 100);
    assert!(summary.starts_with("a "));
    assert!(!summary.chars().any(char::is_control));
}

#[test]
fn normalized_execute_and_find_tools_keep_special_results() {
    for (tool, input, output, kind) in [
        (
            "execute",
            json!({"code":"return 1"}),
            json!({"result":1}).to_string(),
            "script",
        ),
        (
            "find_tools",
            json!({"task":"search"}),
            json!({"kind":"domains","domains":["linear"]}).to_string(),
            "find_tools",
        ),
    ] {
        let agy_blocks = agy(&[
            call(&format!("mcp_mcptools_{tool}"), input.clone()),
            update("completed", Some(&output)),
        ]);
        let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
        let invocation = json!({"type":"assistant", "message":{"content":[{"type":"tool_use", "id":"c1", "name":format!("mcp__mcptools__{tool}"), "input":input}]}});
        let result = json!({"type":"user", "message":{"content":[{"type":"tool_result", "tool_use_id":"c1", "content":output}]}});
        let mut claude = collector.process_line(&invocation.to_string(), &NoFiles);
        claude.extend(collector.process_line(&result.to_string(), &NoFiles));
        assert_eq!(agy_blocks, claude);
        assert_eq!(
            serde_json::to_value(&agy_blocks[1]).unwrap()["result_type"],
            kind
        );
    }
}
