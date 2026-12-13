use super::*;
use ralph_core::stream::blocks::{ChatOp, ChatReply, ToolInvocationBlock};

#[test]
fn typed_chat_blocks_round_trip_and_reject_invalid_wire() {
    let replies = [
        json!({"kind":"workers","roster":{"rows":[{"id":"A","harness":"claude","state":null,"requests":null,"report":"-"}],"omitted":0}}),
        json!({"kind":"workers","roster":{"rows":[],"omitted":0}}),
        json!({"kind":"added","number":4}),
    ];
    for reply in replies {
        let tool = if reply["kind"] == "added" {
            "stage_add"
        } else {
            "workers"
        };
        let block = json!({"type":"tool_result","tool_name":format!("mcp__ralph-chat__{tool}"),"is_error":false,"result_type":"chat_tool","reply":reply});
        let decoded: OutputBlock = serde_json::from_value(block.clone()).expect("typed reply");
        assert_eq!(serde_json::to_value(&decoded).unwrap(), block);
        let frame = ServerMsg::Turn {
            event: TurnEvent::Blocks(vec![decoded]),
        };
        let raw = encode_frame(3, &frame);
        let decoded = decode_frame::<ServerMsg>(&raw).unwrap().body;
        assert_eq!(
            serde_json::to_value(decoded).unwrap(),
            serde_json::to_value(frame).unwrap()
        );
    }
    for reply in [
        json!({"kind":"added","number":0}),
        json!({"kind":"added","number":4,"extra":true}),
        json!({"kind":"workers","roster":{"rows":[],"omitted":1}}),
        json!({"kind":"workers","roster":{"rows":[{"id":"bad/id","harness":"claude","state":null,"requests":null,"report":"-"}],"omitted":0}}),
    ] {
        assert!(serde_json::from_value::<ChatReply>(reply).is_err());
    }
    assert!(
        decode_frame::<ServerMsg>(r#"{"v":11,"id":1,"body":{"type":"hello","proto":11}}"#).is_err()
    );
    let invalid = json!({"tool_name":"mcp__ralph-chat__stage_add","invocation_type":"chat_tool","call":{"action":"stage_add","kind":"decision","reference":null,"text":"bad\ntext"}});
    assert!(serde_json::from_value::<ToolInvocationBlock>(invalid).is_err());
}

#[test]
fn chat_tool_turn_clips_detail_and_keeps_identity() {
    let block = OutputBlock::tool_result(
        "mcp__ralph-chat__workers",
        true,
        ToolResultVariant::ChatTool {
            reply: ChatReply::Detail {
                op: ChatOp::Workers,
                content: Some("é".repeat(MAX_FRAME_BYTES)),
            },
        },
    );
    let raw = encode_frame(4, &turn_frame(TurnEvent::Blocks(vec![block])));
    assert!(raw.len() <= MAX_FRAME_BYTES);
    let ServerMsg::Turn {
        event: TurnEvent::Blocks(blocks),
    } = decode_frame::<ServerMsg>(&raw).unwrap().body
    else {
        panic!("expected blocks")
    };
    let OutputBlock::ToolResult(result) = &blocks[0] else {
        panic!("expected result")
    };
    assert!(result.is_error);
    assert_eq!(result.tool_name, "mcp__ralph-chat__workers");
    let ToolResultVariant::ChatTool {
        reply: ChatReply::Detail { op, content },
    } = &result.variant
    else {
        panic!("expected detail")
    };
    assert_eq!(*op, ChatOp::Workers);
    assert!(content.as_deref().unwrap().ends_with('…'));
}
