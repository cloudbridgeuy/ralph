use std::path::Path;

use serde_json::json;

use super::output_block::extract_response_text;
use super::{
    Files, ImageFile, LaunchMode, OutputBlock, StreamCollector, SubagentInvocation, SubagentResult,
    ToolInvocationVariant, ToolResultVariant, VerboseToolsConfig,
};
use crate::stream::{ModelName, SubagentName};
use crate::worker::{AgyEvent, AgyStream};

struct EmptyFiles;

impl Files for EmptyFiles {
    fn read_text(&self, _path: &Path) -> Option<String> {
        None
    }

    fn exists(&self, _path: &Path) -> bool {
        false
    }

    fn image(&self, path: &str) -> ImageFile {
        ImageFile {
            path: path.to_string(),
            shown: path.into(),
            bytes: None,
        }
    }
}

fn name(raw: &str) -> SubagentName {
    SubagentName::parse(raw).unwrap()
}

#[test]
fn claude_agent_and_task_isolate_nested_prose_and_count_nested_tools() {
    let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
    let lines = [
        r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"Starting.\n"},{"type":"tool_use","id":"a1","name":"Agent","input":{"subagent_type":"evidence-collector","description":"Inspect stream","model":"haiku"}}],"usage":{"input_tokens":1000,"output_tokens":20}}}"#,
        r#"{"type":"assistant","parent_tool_use_id":"a1","message":{"id":"s1","content":[{"type":"text","text":"LEAKED PROSE"},{"type":"tool_use","id":"r1","name":"Read","input":{"file_path":"a.rs"}},{"type":"tool_use","id":"g1","name":"Grep","input":{"pattern":"x"}}],"usage":{"input_tokens":50,"output_tokens":5}}}"#,
        r#"{"type":"user","parent_tool_use_id":"a1","message":{"content":[{"type":"tool_result","tool_use_id":"r1","content":"ok"},{"type":"tool_result","tool_use_id":"g1","content":"ok"}]}}"#,
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a1","content":"Found 2 hits\nmore"}]}}"#,
        r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"tool_use","id":"t1","name":"Task","input":{"prompt":"Legacy task"}}]}}"#,
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"Legacy done"}]}}"#,
        r#"{"type":"assistant","message":{"id":"m3","content":[{"type":"text","text":"Final.\n"}]}}"#,
    ];
    let mut emitted = Vec::new();
    for line in lines {
        emitted.extend(collector.process_line(line, &EmptyFiles));
    }
    assert_eq!(
        (
            collector.pending_subagent_count(),
            collector.pending_tool_count()
        ),
        (0, 0)
    );
    let (_, result) = collector.finish(&EmptyFiles);
    let reply = extract_response_text(&result.output_blocks).unwrap();
    assert!(
        reply.contains("Starting.") && reply.contains("Final."),
        "{reply}"
    );
    assert!(!reply.contains("LEAKED PROSE"), "{reply}");
    assert_eq!(result.costs.context_tokens, Some(1000));
    assert!(emitted.contains(&OutputBlock::tool_result(
        "Agent",
        false,
        ToolResultVariant::Subagent {
            outcome: SubagentResult::Completed {
                label: name("evidence-collector"),
                nested_tools: 2,
                summary: Some("Found 2 hits".into()),
            },
        },
    )));
    assert!(emitted.contains(&OutputBlock::tool_result(
        "Task",
        false,
        ToolResultVariant::Subagent {
            outcome: SubagentResult::Completed {
                label: name("subagent"),
                nested_tools: 0,
                summary: Some("Legacy done".into()),
            },
        },
    )));
}

#[test]
fn agy_invoke_subagent_fixture_emits_launched_with_zero_pending() {
    // Sanitized fixture from /tmp/ralph-plans/GUZ-2083/agy-acp-trace.jsonl lines 7-8.
    let call = json!({
        "sessionUpdate": "tool_call", "toolCallId": "call_sub_1",
        "name": "invoke_subagent", "status": "in_progress", "kind": "other",
        "title": "Run invoke_subagent",
        "rawInput": {"Model": "flash_lite", "Prompt": "Reply PONG.", "Role": "Ping", "TypeName": "research"}
    });
    let ack = json!({
        "sessionUpdate": "tool_call_update", "toolCallId": "call_sub_1",
        "name": "invoke_subagent", "status": "completed", "kind": "other",
        "title": "Run invoke_subagent", "rawInput": call["rawInput"]
    });
    let mut stream = AgyStream::default();
    let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
    let spawn: Vec<_> = stream
        .events(&AgyEvent::Update(&call))
        .into_iter()
        .flat_map(|ev| collector.process_event(ev, &EmptyFiles))
        .collect();
    assert_eq!(collector.pending_subagent_count(), 1);
    assert_eq!(
        spawn,
        vec![OutputBlock::tool_invocation(
            "invoke_subagent",
            ToolInvocationVariant::Subagent {
                call: SubagentInvocation::Spawn {
                    agent_type: Some(name("research")),
                    role: Some("Ping".into()),
                    description: Some("Reply PONG.".into()),
                    model: ModelName::parse("flash_lite"),
                    launch: LaunchMode::Async,
                },
            }
        )]
    );
    let launched: Vec<_> = stream
        .events(&AgyEvent::Update(&ack))
        .into_iter()
        .flat_map(|ev| collector.process_event(ev, &EmptyFiles))
        .collect();
    assert_eq!(collector.pending_subagent_count(), 0);
    assert_eq!(
        launched,
        vec![OutputBlock::tool_result(
            "invoke_subagent",
            false,
            ToolResultVariant::Subagent {
                outcome: SubagentResult::Launched {
                    label: name("Ping")
                },
            }
        )]
    );
}

#[test]
fn agy_send_message_and_failed_subagent_emit_typed_outcomes() {
    let mut stream = AgyStream::default();
    let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
    let updates = [
        json!({"sessionUpdate": "tool_call", "toolCallId": "m1", "name": "send_message", "rawInput": {"Recipient": "conv-1", "Message": "Check line 10"}}),
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "m1", "status": "completed", "rawOutput": {"output": "delivered"}}),
        json!({"sessionUpdate": "tool_call", "toolCallId": "s2", "name": "invoke_subagent", "rawInput": {"TypeName": "research", "Role": "Reader", "Prompt": "   "}}),
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "s2", "status": "failed", "rawOutput": {"output": "quota reached"}}),
    ];
    let blocks: Vec<_> = updates
        .iter()
        .flat_map(|u| stream.events(&AgyEvent::Update(u)))
        .flat_map(|ev| collector.process_event(ev, &EmptyFiles))
        .collect();
    assert_eq!(
        blocks[1],
        OutputBlock::tool_result(
            "send_message",
            false,
            ToolResultVariant::Subagent {
                outcome: SubagentResult::MessageDelivered {
                    recipient: name("conv-1"),
                    summary: Some("delivered".into()),
                },
            }
        )
    );
    assert_eq!(
        blocks[3],
        OutputBlock::tool_result(
            "invoke_subagent",
            true,
            ToolResultVariant::Subagent {
                outcome: SubagentResult::Failed {
                    label: name("Reader"),
                    summary: Some("quota reached".into()),
                },
            }
        )
    );
}
