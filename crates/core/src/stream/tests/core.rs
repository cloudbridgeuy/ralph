use crate::stream::*;

#[test]
fn test_system_init_event() {
    let json = r#"{
            "type": "system",
            "subtype": "init",
            "session_id": "f5b6aaac-4316-454a-b086-a3f9e4351b1e",
            "model": "claude-opus-4-5-20251101",
            "tools": ["Glob", "Read"]
        }"#;

    let event: StreamEvent = serde_json::from_str(json).unwrap();
    match event {
        StreamEvent::System(sys) => {
            assert_eq!(sys.subtype, Some(SystemSubtype::Init));
            assert_eq!(
                sys.session_id,
                SessionId::parse("f5b6aaac-4316-454a-b086-a3f9e4351b1e")
            );
            assert_eq!(sys.model, ModelName::parse("claude-opus-4-5-20251101"));
        }
        _ => panic!("Expected System event"),
    }
}

#[test]
fn test_assistant_text_event() {
    let json = r#"{
            "type": "assistant",
            "message": {
                "id": "msg_01ABC",
                "content": [
                    {"type": "text", "text": "I'll help you implement this feature."}
                ],
                "model": "claude-opus-4-5-20251101",
                "stop_reason": "end_turn"
            }
        }"#;

    let event: StreamEvent = serde_json::from_str(json).unwrap();
    match event {
        StreamEvent::Assistant(ast) => {
            assert_eq!(ast.message.id, MessageId::parse("msg_01ABC"));
            assert_eq!(ast.message.content.len(), 1);
            match &ast.message.content[0] {
                ContentBlock::Text { text } => {
                    assert_eq!(text, "I'll help you implement this feature.");
                }
                _ => panic!("Expected Text content"),
            }
            assert_eq!(ast.message.stop_reason, Some(StopReason::EndTurn));
        }
        _ => panic!("Expected Assistant event"),
    }
}

#[test]
fn test_assistant_tool_use_event() {
    let json = r#"{
            "type": "assistant",
            "message": {
                "id": "msg_01DEF",
                "content": [
                    {"type": "text", "text": "Let me search for files."},
                    {
                        "type": "tool_use",
                        "id": "toolu_01YWLzHW2VBHQSz8VV1oCGSp",
                        "name": "Glob",
                        "input": {"pattern": ".github/workflows/*.yml"}
                    }
                ],
                "stop_reason": "tool_use"
            }
        }"#;

    let event: StreamEvent = serde_json::from_str(json).unwrap();
    match event {
        StreamEvent::Assistant(ast) => {
            assert_eq!(ast.message.content.len(), 2);
            match &ast.message.content[0] {
                ContentBlock::Text { text } => {
                    assert_eq!(text, "Let me search for files.");
                }
                _ => panic!("Expected Text content"),
            }
            match &ast.message.content[1] {
                ContentBlock::ToolUse { id, name, input } => {
                    assert_eq!(id, "toolu_01YWLzHW2VBHQSz8VV1oCGSp");
                    assert_eq!(name, "Glob");
                    assert_eq!(input["pattern"], ".github/workflows/*.yml");
                }
                _ => panic!("Expected ToolUse content"),
            }
        }
        _ => panic!("Expected Assistant event"),
    }
}

#[test]
fn test_user_tool_result_event() {
    let json = r#"{
            "type": "user",
            "message": {
                "id": "msg_02GHI",
                "content": [
                    {
                        "type": "tool_result",
                        "tool_use_id": "toolu_01YWLzHW2VBHQSz8VV1oCGSp",
                        "content": "/Users/dev/project/.github/workflows/ci.yml\n/Users/dev/project/.github/workflows/release.yml"
                    }
                ]
            }
        }"#;

    let event: StreamEvent = serde_json::from_str(json).unwrap();
    match event {
        StreamEvent::User(usr) => {
            assert_eq!(usr.message.id, MessageId::parse("msg_02GHI"));
            assert_eq!(usr.message.content.len(), 1);
            let result = &usr.message.content[0];
            assert_eq!(
                result.tool_use_id,
                ToolCallId::parse("toolu_01YWLzHW2VBHQSz8VV1oCGSp")
            );
            assert!(result.output().unwrap().contains("ci.yml"));
            assert!(!result.is_error());
        }
        _ => panic!("Expected User event"),
    }
}

#[test]
fn test_user_tool_error_result() {
    let json = r#"{
            "type": "user",
            "message": {
                "content": [
                    {
                        "type": "tool_result",
                        "tool_use_id": "toolu_error",
                        "content": "Permission denied",
                        "is_error": true
                    }
                ]
            }
        }"#;

    let event: StreamEvent = serde_json::from_str(json).unwrap();
    match event {
        StreamEvent::User(usr) => {
            let result = &usr.message.content[0];
            assert!(result.is_error());
            assert_eq!(result.output(), Some("Permission denied"));
        }
        _ => panic!("Expected User event"),
    }
}

#[test]
fn test_result_event() {
    let json = r#"{
            "type": "result",
            "subtype": "success",
            "total_cost_usd": 0.226354,
            "duration_ms": 40966,
            "session_id": "f5b6aaac-4316-454a-b086-a3f9e4351b1e",
            "num_turns": 5,
            "usage": {
                "input_tokens": 712,
                "output_tokens": 2971,
                "cache_read_input_tokens": 107476,
                "cache_creation_input_tokens": 12504
            }
        }"#;

    let event: StreamEvent = serde_json::from_str(json).unwrap();
    match event {
        StreamEvent::Result(res) => {
            assert_eq!(res.subtype, Some(ResultSubtype::Success));
            assert_eq!(res.total_cost_usd, Some(0.226354));
            assert_eq!(res.get_cost_usd(), Some(0.226354));
            assert_eq!(res.duration_ms, Some(40966));
            assert_eq!(
                res.session_id,
                SessionId::parse("f5b6aaac-4316-454a-b086-a3f9e4351b1e")
            );
            assert_eq!(res.num_turns, Some(5));

            let usage = res.usage.unwrap();
            assert_eq!(usage.input_tokens, 712);
            assert_eq!(usage.output_tokens, 2971);
            assert_eq!(usage.cache_read_input_tokens, Some(107476));
            assert_eq!(usage.cache_creation_input_tokens, Some(12504));
        }
        _ => panic!("Expected Result event"),
    }
}

#[test]
fn test_result_event_alternative_cost_field() {
    let json = r#"{
            "type": "result",
            "cost_usd": 0.15,
            "duration_ms": 30000
        }"#;

    let event: StreamEvent = serde_json::from_str(json).unwrap();
    match event {
        StreamEvent::Result(res) => {
            assert_eq!(res.cost_usd, Some(0.15));
            assert_eq!(res.total_cost_usd, None);
            assert_eq!(res.get_cost_usd(), Some(0.15));
        }
        _ => panic!("Expected Result event"),
    }
}

#[test]
fn test_empty_content_arrays() {
    let json = r#"{
            "type": "assistant",
            "message": {
                "content": []
            }
        }"#;

    let event: StreamEvent = serde_json::from_str(json).unwrap();
    match event {
        StreamEvent::Assistant(ast) => {
            assert!(ast.message.content.is_empty());
        }
        _ => panic!("Expected Assistant event"),
    }
}

#[test]
fn test_missing_optional_fields() {
    let json = r#"{
            "type": "system"
        }"#;

    let event: StreamEvent = serde_json::from_str(json).unwrap();
    match event {
        StreamEvent::System(sys) => {
            assert_eq!(sys.subtype, None);
            assert_eq!(sys.session_id, None);
            assert_eq!(sys.model, None);
        }
        _ => panic!("Expected System event"),
    }
}

#[test]
fn test_usage_defaults() {
    let usage = Usage::default();
    assert_eq!(usage.input_tokens, 0);
    assert_eq!(usage.output_tokens, 0);
    assert_eq!(usage.cache_read_input_tokens, None);
    assert_eq!(usage.cache_creation_input_tokens, None);
}

#[test]
fn test_round_trip_serialization() {
    let original = StreamEvent::System(SystemEvent {
        subtype: Some(SystemSubtype::Init),
        session_id: SessionId::parse("test-session"),
        model: ModelName::parse("claude-opus-4-5-20251101"),
    });

    let json = serde_json::to_string(&original).unwrap();
    let deserialized: StreamEvent = serde_json::from_str(&json).unwrap();
    assert_eq!(original, deserialized);
}

#[test]
fn test_content_block_text_round_trip() {
    let block = ContentBlock::Text {
        text: "Hello, world!".to_string(),
    };
    let json = serde_json::to_string(&block).unwrap();
    let deserialized: ContentBlock = serde_json::from_str(&json).unwrap();
    assert_eq!(block, deserialized);
}

#[test]
fn test_content_block_tool_use_round_trip() {
    let block = ContentBlock::ToolUse {
        id: ToolCallId::parse("toolu_123").unwrap(),
        name: ToolName::Builtin(BuiltinTool::Edit),
        input: serde_json::json!({
            "file_path": "/src/main.rs",
            "old_string": "foo",
            "new_string": "bar"
        }),
    };
    let json = serde_json::to_string(&block).unwrap();
    let deserialized: ContentBlock = serde_json::from_str(&json).unwrap();
    assert_eq!(block, deserialized);
}

#[test]
fn hidden_references_cannot_be_error_and_clears_call() {
    let hidden: StreamEvent = serde_json::from_str(
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"tool_reference","tool_name":"a"}]}]}}"#,
    )
    .unwrap();
    let StreamEvent::User(usr) = hidden else {
        panic!("expected user event");
    };
    let result = &usr.message.content[0];
    assert_eq!(result.body, ToolResultBody::HiddenReferences);
    assert!(result.is_hidden());
    assert!(!result.is_error());
}

#[test]
fn tool_use_parses_builtin_mcp_and_other_tool_names() {
    let json = r#"{"type":"assistant","message":{"content":[
        {"type":"tool_use","id":"t1","name":"Read","input":{}},
        {"type":"tool_use","id":"t2","name":"mcp__ralph-chat__search","input":{}},
        {"type":"tool_use","id":"t3","name":"ToolSearch","input":{}}
    ]}}"#;
    let StreamEvent::Assistant(ast) = serde_json::from_str(json).unwrap() else {
        panic!("expected assistant event");
    };
    let names: Vec<&ToolName> = ast
        .message
        .content
        .iter()
        .map(|block| match block {
            ContentBlock::ToolUse { name, .. } => name,
            _ => panic!("expected tool_use"),
        })
        .collect();
    assert_eq!(
        names,
        vec![
            &ToolName::Builtin(BuiltinTool::Read),
            &ToolName::Mcp {
                server: "ralph-chat".to_string(),
                tool: "search".to_string(),
            },
            &ToolName::Other("ToolSearch".to_string()),
        ]
    );
    assert!(crate::chat_send_it::is_step_result_tool(
        &ToolName::parse_wire("mcp__send-it__step_result")
    ));
}

#[test]
fn empty_session_or_model_on_wire_normalizes_to_none() {
    let sys_event: StreamEvent =
        serde_json::from_str(r#"{"type":"system","subtype":"init","session_id":"","model":""}"#)
            .unwrap();
    let StreamEvent::System(sys) = sys_event else {
        panic!("expected system event");
    };
    assert!(sys.session_id.is_none(), "got {:?}", sys.session_id);
    assert!(sys.model.is_none(), "got {:?}", sys.model);

    let res_event: StreamEvent =
        serde_json::from_str(r#"{"type":"result","session_id":""}"#).unwrap();
    let StreamEvent::Result(res) = res_event else {
        panic!("expected result event");
    };
    assert!(res.session_id.is_none(), "got {:?}", res.session_id);
}

#[test]
fn unknown_subtypes_and_reasons_round_trip_as_other() {
    let sys: SystemSubtype = serde_json::from_str(r#""future_sys""#).unwrap();
    assert_eq!(sys, SystemSubtype::Other("future_sys".to_string()));
    assert_eq!(serde_json::to_string(&sys).unwrap(), r#""future_sys""#);

    let res: ResultSubtype = serde_json::from_str(r#""future_res""#).unwrap();
    assert_eq!(res, ResultSubtype::Other("future_res".to_string()));
    assert_eq!(serde_json::to_string(&res).unwrap(), r#""future_res""#);

    let stop: StopReason = serde_json::from_str(r#""future_stop""#).unwrap();
    assert_eq!(stop, StopReason::Other("future_stop".to_string()));
    assert_eq!(serde_json::to_string(&stop).unwrap(), r#""future_stop""#);

    let term: TerminalReason = serde_json::from_str(r#""future_term""#).unwrap();
    assert_eq!(term, TerminalReason::Other("future_term".to_string()));
    assert_eq!(serde_json::to_string(&term).unwrap(), r#""future_term""#);
    assert_eq!(
        TerminalReason::from(&StopReason::EndTurn),
        TerminalReason::EndTurn
    );
    assert_eq!(
        serde_json::from_str::<TerminalReason>(r#""blocking_limit""#).unwrap(),
        TerminalReason::BlockingLimit
    );
}

#[test]
fn acp_and_claude_mcp_names_parse_to_identical_tool_name() {
    let from_claude = ToolName::parse_wire("mcp__ralph-chat__search");
    let from_acp = ToolName::from_acp("mcp_ralph-chat_search");
    assert_eq!(from_claude, from_acp);
    assert!(from_claude.is_mcp("ralph-chat", "search"));
    assert_eq!(from_claude.as_wire_name(), "mcp__ralph-chat__search");

    assert_eq!(
        ToolName::parse_wire("Read"),
        ToolName::Builtin(BuiltinTool::Read)
    );
    assert_eq!(
        ToolName::from_acp("Read"),
        ToolName::Builtin(BuiltinTool::Read)
    );
    assert_eq!(
        ToolName::parse_wire("ToolSearch"),
        ToolName::Other("ToolSearch".to_string())
    );
    assert_eq!(ToolCallId::parse(""), None);
    assert_eq!(ToolOutput::new(""), None);
    assert_eq!(
        ToolOutput::new("ok").as_ref().map(ToolOutput::as_str),
        Some("ok")
    );
}
