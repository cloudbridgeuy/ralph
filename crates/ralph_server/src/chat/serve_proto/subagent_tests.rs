use super::*;
use ralph_core::stream::blocks::{
    LaunchMode, OutputBlock, SubagentInvocation, SubagentResult, ToolInvocationVariant,
    ToolResultVariant,
};
use ralph_core::stream::{ModelName, SubagentName};
use ralph_core::turn_event::TurnEvent;

fn name(raw: &str) -> SubagentName {
    SubagentName::parse(raw).unwrap()
}

#[test]
fn subagent_blocks_round_trip_through_server_msg_turn() {
    let blocks = vec![
        OutputBlock::tool_invocation(
            "Agent",
            ToolInvocationVariant::Subagent {
                call: SubagentInvocation::Spawn {
                    agent_type: Some(name("implementer")),
                    role: None,
                    description: Some("Edit stream".into()),
                    model: ModelName::parse("sonnet"),
                    launch: LaunchMode::Sync,
                },
            },
        ),
        OutputBlock::tool_invocation(
            "send_message",
            ToolInvocationVariant::Subagent {
                call: SubagentInvocation::Message {
                    recipient: name("conv-7"),
                    preview: Some("ping".into()),
                },
            },
        ),
        OutputBlock::tool_result(
            "invoke_subagent",
            false,
            ToolResultVariant::Subagent {
                outcome: SubagentResult::Launched {
                    label: name("Ping"),
                },
            },
        ),
        OutputBlock::tool_result(
            "Agent",
            false,
            ToolResultVariant::Subagent {
                outcome: SubagentResult::Completed {
                    label: name("implementer"),
                    nested_tools: 4,
                    summary: Some("all green".into()),
                },
            },
        ),
        OutputBlock::tool_result(
            "send_message",
            false,
            ToolResultVariant::Subagent {
                outcome: SubagentResult::MessageDelivered {
                    recipient: name("conv-7"),
                    summary: Some("ok".into()),
                },
            },
        ),
        OutputBlock::tool_result(
            "Agent",
            true,
            ToolResultVariant::Subagent {
                outcome: SubagentResult::Failed {
                    label: name("implementer"),
                    summary: Some("boom".into()),
                },
            },
        ),
    ];
    let frame = ServerMsg::Turn {
        event: TurnEvent::Blocks(blocks.clone()),
    };
    let decoded = decode_frame::<ServerMsg>(&encode_frame(7, &frame)).unwrap();
    assert_eq!(decoded.v, super::VERSION);
    assert!(
        matches!(decoded.body, ServerMsg::Turn { event: TurnEvent::Blocks(rt) } if rt == blocks)
    );
}

#[test]
fn serve_turn_frame_truncates_oversize_subagent_result_summary() {
    let block = OutputBlock::tool_result(
        "Agent",
        false,
        ToolResultVariant::Subagent {
            outcome: SubagentResult::Completed {
                label: name("evidence-collector"),
                nested_tools: 2,
                summary: Some("s".repeat(MAX_FRAME_BYTES)),
            },
        },
    );
    let frame = turn_frame(TurnEvent::Blocks(vec![block]));
    assert!(encode_frame(0, &frame).len() <= MAX_FRAME_BYTES);
    let ServerMsg::Turn {
        event: TurnEvent::Blocks(blocks),
    } = frame
    else {
        panic!("expected Turn::Blocks")
    };
    let OutputBlock::ToolResult(res) = &blocks[0] else {
        panic!("expected ToolResult")
    };
    let ToolResultVariant::Subagent {
        outcome: SubagentResult::Completed { summary, .. },
    } = &res.variant
    else {
        panic!("expected Completed")
    };
    assert!(summary.as_deref().is_some_and(|s| s.ends_with('…')));
}
