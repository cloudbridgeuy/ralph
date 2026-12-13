use serde_json::{json, Value};

use crate::render::{RenderContext, Viewport};
use crate::stream_processor::render_block::render_block;
use crate::stream_processor::StreamProcessor;

fn call(input: Value) -> Value {
    named_call("mcp__mcptools__find_tools", input)
}

fn named_call(name: &str, input: Value) -> Value {
    json!({"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"a","name":name,"input":input}]}})
}

fn reply(text: &str) -> Value {
    json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a","content":[{"type":"text","text":text}],"is_error":false}]}})
}

fn tool(name: &str, doc: &str, score: Option<f64>) -> Value {
    let declaration = format!(
        "interface {name}Input {{\n  id: string;\n  /** a long field note */\n  limit?: number;\n}}\n\n/** {doc} */\ndeclare function {name}(input: {name}Input): Promise<void>;\n"
    );
    let mut tool = json!({"declaration": declaration, "domain": "linear", "name": name});
    if let Some(score) = score {
        tool["score"] = json!(score);
    }
    tool
}

fn show(lines: &[Value]) -> String {
    let mut processor = StreamProcessor::with_options(false, true);
    for line in lines {
        processor.process_line(&line.to_string());
    }
    let ctx = RenderContext::new(&processor.renderer.code_highlighter, false)
        .with_viewport(Viewport::fixed(80, 24));
    processor
        .output_blocks()
        .iter()
        .map(|block| render_block(&ctx, block, None))
        .collect()
}

#[test]
fn a_ranked_result_prints_rows_and_no_declarations() {
    let payload = json!({
        "backend": "jev",
        "kind": "rank",
        "none": 0.02,
        "tools": [
            tool("linear_issue_get", "Get a Linear issue by id. Returns history.", Some(1.0)),
            tool("linear_issue_update", "Update a Linear issue", Some(0.41)),
        ],
        "usage": "Call a single tool with tools.mcptools.call_tool"
    });
    let shown = show(&[
        call(json!({"task": "get linear issue", "k": 2})),
        reply(&payload.to_string()),
    ]);
    assert_eq!(
        shown,
        "> Find tools get linear issue  k:2
  2 tools
    linear_issue_get     1.00  Get a Linear issue by id.
    linear_issue_update  0.41  Update a Linear issue
"
    );
}

#[test]
fn a_domain_result_is_a_few_lines_however_many_tools_it_lists() {
    let tools: Vec<Value> = (0..38)
        .map(|n| tool(&format!("linear_tool_{n}"), "Does a thing", None))
        .collect();
    let payload = json!({"domain": "linear", "kind": "domain", "tools": tools, "usage": "u"});
    let shown = show(&[
        call(json!({"domain": "linear"})),
        reply(&payload.to_string()),
    ]);
    assert!(shown.lines().count() <= 8, "{shown}");
    assert!(shown.contains("38 tools"), "{shown}");
    assert!(shown.contains("… 33 more"), "{shown}");
    assert!(!shown.contains("interface"), "{shown}");
}

#[test]
fn empty_search_names_the_operation() {
    for (is_error, expected) in [(false, "OK Find tools"), (true, "ERR Find tools")] {
        let result = json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a","content":[],"is_error":is_error}]}});
        let shown = show(&[call(json!({})), result]);
        assert!(shown.contains(expected), "{shown}");
        assert!(!shown.contains("(no output)"), "{shown}");
    }
}

#[test]
fn search_flags_and_domains_remain_visible() {
    let shown = show(&[
        call(json!({"domain": "linear", "namesOnly": true, "listDomains": true})),
        reply(&json!({"kind": "domains", "domains": ["linear", "slack"]}).to_string()),
    ]);
    assert!(
        shown.contains("Find tools linear  namesOnly  domains"),
        "{shown}"
    );
    assert!(
        shown.contains("linear") && shown.contains("slack"),
        "{shown}"
    );
}

#[test]
fn other_servers_keep_generic_search_rendering() {
    let shown = show(&[
        named_call("mcp__other__find_tools", json!({"task": "lookup"})),
        reply("unfamiliar result"),
    ]);
    assert!(shown.contains("mcp__other__find_tools"), "{shown}");
    assert!(shown.contains("unfamiliar result"), "{shown}");
    assert!(!shown.contains("Find tools"), "{shown}");
}

#[test]
fn nonempty_search_fallback_and_errors_remain_visible() {
    let fallback = show(&[call(json!({})), reply("unrecognized response")]);
    assert!(fallback.contains("unrecognized response"), "{fallback}");
    let error = json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a","content":"search failed","is_error":true}]}});
    let shown = show(&[call(json!({})), error]);
    assert!(shown.contains("search failed"), "{shown}");
}
