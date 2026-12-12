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
