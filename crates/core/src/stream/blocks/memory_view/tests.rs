use serde_json::{json, Value};

use super::*;
use crate::stream::ToolInvocation;

fn call(tool: &str, input: Value) -> MemoryCall {
    MemoryCall::from_invocation(&ToolInvocation {
        id: "t1".into(),
        name: format!("mcp__ralph-chat__{tool}"),
        input,
    })
    .unwrap()
}

fn text(line: &[Span]) -> String {
    line.iter().map(|span| span.text.as_str()).collect()
}

#[test]
fn only_the_four_chat_memory_tools_are_recognised() {
    assert_eq!(
        MemoryTool::from_name("mcp__ralph-chat__zoom"),
        Some(MemoryTool::Zoom)
    );
    for name in ["Read", "mcp__other__read", "mcp__ralph-chat__reply"] {
        assert_eq!(MemoryTool::from_name(name), None, "{name}");
    }
}

#[test]
fn queries_read_as_plain_words() {
    for (tool, input, shown) in [
        ("recall", json!({"pattern":"a|b"}), "Recall  /a|b/"),
        (
            "recall",
            json!({"pattern":"a\n\u{1b}[31mb","thread":"t7"}),
            "Recall  /a [31mb/  thread:t7",
        ),
        ("zoom", json!({"id":"9216-9219"}), "Zoom    #9216-9219"),
        ("zoom", json!({"id":"#t7:0"}), "Zoom    #t7:0"),
        ("zoom", json!({"id":12}), "Zoom    #12"),
        ("zoom", json!({}), "Zoom    "),
        (
            "search",
            json!({"query":"lost reply","role":"user","since":"2026-12-01"}),
            "Search  \"lost reply\"  role:user  since 12-01",
        ),
        (
            "search",
            json!({"tag":"decision","until":"yesterday","cursor":"x"}),
            "Search  tag:decision  until yesterday  next page",
        ),
        (
            "read",
            json!({"id":"9240-9250","mode":"raw"}),
            "Read    #9240-9250  raw",
        ),
    ] {
        assert_eq!(text(&call_line(&call(tool, input), 78)), shown);
    }
}
