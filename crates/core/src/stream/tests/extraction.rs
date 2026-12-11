use crate::stream::*;

fn msg_id(id: &str) -> Option<MessageId> {
    MessageId::parse(id)
}

fn call_id(id: &str) -> ToolCallId {
    ToolCallId::parse(id).unwrap()
}

#[test]
fn test_assistant_message_extract_text_single_content() {
    let message = AssistantMessage {
        id: msg_id("msg_01"),
        content: vec![ContentBlock::Text {
            text: "Hello, world!".to_string(),
        }],
        model: None,
        stop_reason: None,
        usage: None,
    };

    assert_eq!(message.extract_text(), "Hello, world!");
}

#[test]
fn test_assistant_message_extract_text_multi_content() {
    let message = AssistantMessage {
        id: None,
        content: vec![
            ContentBlock::Text {
                text: "First part. ".to_string(),
            },
            ContentBlock::ToolUse {
                id: call_id("toolu_01"),
                name: ToolName::Builtin(BuiltinTool::Read),
                input: serde_json::json!({"file_path": "/test.rs"}),
            },
            ContentBlock::Text {
                text: "Second part.".to_string(),
            },
        ],
        model: None,
        stop_reason: None,
        usage: None,
    };

    assert_eq!(message.extract_text(), "First part. Second part.");
}

#[test]
fn test_assistant_message_extract_text_tool_only() {
    let message = AssistantMessage {
        id: None,
        content: vec![
            ContentBlock::ToolUse {
                id: call_id("toolu_01"),
                name: ToolName::Builtin(BuiltinTool::Glob),
                input: serde_json::json!({"pattern": "*.rs"}),
            },
            ContentBlock::ToolUse {
                id: call_id("toolu_02"),
                name: ToolName::Builtin(BuiltinTool::Read),
                input: serde_json::json!({"file_path": "/test.rs"}),
            },
        ],
        model: None,
        stop_reason: None,
        usage: None,
    };

    assert_eq!(message.extract_text(), "");
}

#[test]
fn test_assistant_message_extract_text_empty_content() {
    let message = AssistantMessage {
        id: None,
        content: vec![],
        model: None,
        stop_reason: None,
        usage: None,
    };

    assert_eq!(message.extract_text(), "");
}

#[test]
fn test_assistant_message_extract_text_preserves_ordering() {
    let message = AssistantMessage {
        id: None,
        content: vec![
            ContentBlock::Text {
                text: "A".to_string(),
            },
            ContentBlock::Text {
                text: "B".to_string(),
            },
            ContentBlock::Text {
                text: "C".to_string(),
            },
        ],
        model: None,
        stop_reason: None,
        usage: None,
    };

    assert_eq!(message.extract_text(), "ABC");
}

#[test]
fn test_assistant_event_extract_text() {
    let event = AssistantEvent {
        message: AssistantMessage {
            id: msg_id("msg_01"),
            content: vec![ContentBlock::Text {
                text: "Hello from assistant event!".to_string(),
            }],
            model: None,
            stop_reason: None,
            usage: None,
        },
    };

    assert_eq!(event.extract_text(), "Hello from assistant event!");
}

// ==========================================================================
// IterationMetadata extraction tests (Story #17)
// ==========================================================================

#[test]
fn test_iteration_metadata_new() {
    let metadata = IterationMetadata::new();
    assert!(metadata.is_empty());
    assert_eq!(metadata.session_id, None);
    assert_eq!(metadata.model, None);
}

#[test]
fn test_iteration_metadata_is_empty() {
    let empty = IterationMetadata::default();
    assert!(empty.is_empty());

    let with_session_id = IterationMetadata {
        session_id: SessionId::parse("abc"),
        ..Default::default()
    };
    assert!(!with_session_id.is_empty());

    let with_model = IterationMetadata {
        model: ModelName::parse("claude"),
        ..Default::default()
    };
    assert!(!with_model.is_empty());
}

#[test]
fn test_system_event_is_init() {
    let init_event = SystemEvent {
        subtype: Some(SystemSubtype::Init),
        session_id: None,
        model: None,
    };
    assert!(init_event.is_init());

    let other_event = SystemEvent {
        subtype: Some(SystemSubtype::Other("other".to_string())),
        session_id: None,
        model: None,
    };
    assert!(!other_event.is_init());

    let no_subtype = SystemEvent {
        subtype: None,
        session_id: None,
        model: None,
    };
    assert!(!no_subtype.is_init());
}

#[test]
fn test_system_event_extract_metadata() {
    let event = SystemEvent {
        subtype: Some(SystemSubtype::Init),
        session_id: SessionId::parse("session-123"),
        model: ModelName::parse("claude-opus-4-5-20251101"),
    };

    let metadata = event.extract_metadata();
    assert_eq!(metadata.session_id, SessionId::parse("session-123"));
    assert_eq!(metadata.model, ModelName::parse("claude-opus-4-5-20251101"));
}

#[test]
fn test_system_event_extract_metadata_missing_fields() {
    let event = SystemEvent {
        subtype: Some(SystemSubtype::Init),
        session_id: None,
        model: None,
    };

    let metadata = event.extract_metadata();
    assert_eq!(metadata.session_id, None);
    assert_eq!(metadata.model, None);
    assert!(metadata.is_empty());
}

#[test]
fn test_extract_metadata_from_events_init_present() {
    let events = vec![
        StreamEvent::System(SystemEvent {
            subtype: Some(SystemSubtype::Init),
            session_id: SessionId::parse("f5b6aaac-4316-454a"),
            model: ModelName::parse("claude-opus-4-5-20251101"),
        }),
        StreamEvent::Assistant(AssistantEvent {
            message: AssistantMessage {
                id: msg_id("msg_01"),
                content: vec![ContentBlock::Text {
                    text: "Hello!".to_string(),
                }],
                model: None,
                stop_reason: None,
                usage: None,
            },
        }),
    ];

    let metadata = extract_metadata_from_events(&events);
    assert!(metadata.is_some());
    let meta = metadata.unwrap();
    assert_eq!(meta.session_id, SessionId::parse("f5b6aaac-4316-454a"));
    assert_eq!(meta.model, ModelName::parse("claude-opus-4-5-20251101"));
}

#[test]
fn test_extract_metadata_from_events_no_system_event() {
    let events = vec![StreamEvent::Assistant(AssistantEvent {
        message: AssistantMessage {
            id: msg_id("msg_01"),
            content: vec![ContentBlock::Text {
                text: "Hello!".to_string(),
            }],
            model: None,
            stop_reason: None,
            usage: None,
        },
    })];

    let metadata = extract_metadata_from_events(&events);
    assert!(metadata.is_none());
}

#[test]
fn test_extract_metadata_from_events_non_init_system_event() {
    let events = vec![StreamEvent::System(SystemEvent {
        subtype: Some(SystemSubtype::Other("other".to_string())),
        session_id: SessionId::parse("abc"),
        model: ModelName::parse("claude"),
    })];

    let metadata = extract_metadata_from_events(&events);
    assert!(metadata.is_none());
}

#[test]
fn test_extract_metadata_from_events_empty_events() {
    let events: Vec<StreamEvent> = vec![];
    let metadata = extract_metadata_from_events(&events);
    assert!(metadata.is_none());
}

#[test]
fn test_extract_metadata_from_events_first_init_wins() {
    // If there are multiple init events, the first one should be returned
    let events = vec![
        StreamEvent::System(SystemEvent {
            subtype: Some(SystemSubtype::Init),
            session_id: SessionId::parse("first-session"),
            model: ModelName::parse("model-1"),
        }),
        StreamEvent::System(SystemEvent {
            subtype: Some(SystemSubtype::Init),
            session_id: SessionId::parse("second-session"),
            model: ModelName::parse("model-2"),
        }),
    ];

    let metadata = extract_metadata_from_events(&events);
    assert!(metadata.is_some());
    let meta = metadata.unwrap();
    assert_eq!(meta.session_id, SessionId::parse("first-session"));
    assert_eq!(meta.model, ModelName::parse("model-1"));
}

#[test]
fn test_extract_metadata_from_events_or_default_with_init() {
    let events = vec![StreamEvent::System(SystemEvent {
        subtype: Some(SystemSubtype::Init),
        session_id: SessionId::parse("session-456"),
        model: ModelName::parse("claude-sonnet"),
    })];

    let metadata = extract_metadata_from_events_or_default(&events);
    assert!(!metadata.is_empty());
    assert_eq!(metadata.session_id, SessionId::parse("session-456"));
    assert_eq!(metadata.model, ModelName::parse("claude-sonnet"));
}

#[test]
fn test_extract_metadata_from_events_or_default_no_init() {
    let events: Vec<StreamEvent> = vec![];
    let metadata = extract_metadata_from_events_or_default(&events);
    assert!(metadata.is_empty());
    assert_eq!(metadata.session_id, None);
    assert_eq!(metadata.model, None);
}

#[test]
fn test_iteration_metadata_serialization() {
    let metadata = IterationMetadata {
        session_id: SessionId::parse("abc-123"),
        model: ModelName::parse("claude-opus-4-5"),
    };

    let json = serde_json::to_string(&metadata).unwrap();
    let roundtrip: IterationMetadata = serde_json::from_str(&json).unwrap();

    assert_eq!(metadata, roundtrip);
}

#[test]
fn test_iteration_metadata_serialization_empty_fields_skipped() {
    let metadata = IterationMetadata {
        session_id: SessionId::parse("abc"),
        model: None,
    };

    let json = serde_json::to_string(&metadata).unwrap();
    assert!(!json.contains("\"model\""));
    // But session_id should be present
    assert!(json.contains("\"session_id\""));
}

#[test]
fn test_extract_metadata_init_at_end() {
    // Init event at the end of the list (should still be found)
    let events = vec![
        StreamEvent::Assistant(AssistantEvent {
            message: AssistantMessage {
                id: msg_id("msg_01"),
                content: vec![ContentBlock::Text {
                    text: "Hello!".to_string(),
                }],
                model: None,
                stop_reason: None,
                usage: None,
            },
        }),
        StreamEvent::Result(ResultEvent {
            subtype: None,
            total_cost_usd: Some(0.01),
            cost_usd: None,
            duration_ms: None,
            duration_api_ms: None,
            usage: None,
            session_id: None,
            num_turns: None,
            result: None,
            terminal_reason: None,
            model_usage: Default::default(),
        }),
        StreamEvent::System(SystemEvent {
            subtype: Some(SystemSubtype::Init),
            session_id: SessionId::parse("late-init"),
            model: ModelName::parse("claude-late"),
        }),
    ];

    let metadata = extract_metadata_from_events(&events);
    assert!(metadata.is_some());
    let meta = metadata.unwrap();
    assert_eq!(meta.session_id, SessionId::parse("late-init"));
}

#[test]
fn test_extract_metadata_partial_fields() {
    // Only some fields present - others should be None/empty
    let events = vec![StreamEvent::System(SystemEvent {
        subtype: Some(SystemSubtype::Init),
        session_id: SessionId::parse("session-only"),
        model: None,
    })];

    let metadata = extract_metadata_from_events(&events);
    assert!(metadata.is_some());
    let meta = metadata.unwrap();
    assert_eq!(meta.session_id, SessionId::parse("session-only"));
    assert_eq!(meta.model, None);
    assert!(!meta.is_empty()); // Still not empty since session_id is set
}

const CLAUDE_INIT_LINE: &str = r#"{"type":"system","subtype":"init","cwd":"/tmp/guz1151","session_id":"0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0","tools":["Task","Bash","Read","mcp__chat__help"],"mcp_servers":[{"name":"chat","status":"connected"}],"model":"claude-haiku-5-5","permissionMode":"default","slash_commands":["compact","context"],"apiKeySource":"none","claude_code_version":"2.1.0","output_style":"default","agents":["general-purpose"],"skills":[],"plugins":[{"name":"p","path":"/p"}],"uuid":"1a2b3c4d-0000-0000-0000-000000000000"}"#;

#[test]
fn claude_init_line_with_tool_names_yields_model_and_session() {
    let (events, _) = parse_stream_output(CLAUDE_INIT_LINE);
    let metadata = extract_metadata_from_events_or_default(&events);
    assert_eq!(metadata.model, ModelName::parse("claude-haiku-5-5"));
    assert_eq!(
        metadata.session_id,
        SessionId::parse("0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0")
    );
}
