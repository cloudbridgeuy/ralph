use super::{agy_stream_events, AgyEvent, AgyStream, StreamEvent};
use crate::chat_thinking::{Thought, ThoughtText};
use serde_json::{json, Value};

fn update(kind: &str, text: &str) -> Value {
    json!({"sessionUpdate": kind, "content": {"type": "text", "text": text}})
}

#[test]
fn agy_thinking_precedes_reply_and_worker_mapping_stays_unchanged() {
    let mut stream = AgyStream::for_model("test-model");
    let thought = update("agent_thought_chunk", "one\n");
    assert!(agy_stream_events(&AgyEvent::Update(&thought)).is_empty());
    let (events, thinking) = stream.chat_update(&thought);
    assert!(matches!(events.as_slice(), [StreamEvent::System(_)]));
    assert_eq!(thinking, ThoughtText::parse("one\n").map(Thought::Chunk));
    let (_, thinking) = stream.chat_update(&update("agent_thought_chunk", "two"));
    assert_eq!(thinking, ThoughtText::parse("two").map(Thought::Chunk));
    let (events, thinking) = stream.chat_update(&update("agent_message_chunk", "answer"));
    assert!(events.is_empty());
    assert_eq!(thinking, Some(Thought::End));
    let (events, thinking) =
        stream.chat_update(&json!({"sessionUpdate":"tool_call","toolCallId":"t","name":"Read"}));
    assert_eq!(events.len(), 2);
    assert_eq!(thinking, None);
}

#[test]
fn fx_message_thinking_message_keeps_order_and_closes_on_tool() {
    let mut stream = AgyStream::default();
    let first = json!({"sessionUpdate":"agent_message_chunk","messageId":"a","content":{"type":"text","text":"first"}});
    assert!(stream.chat_update(&first).0.is_empty());
    let thought = update("agent_thought_chunk", "thinking");
    let (events, thinking) = stream.chat_update(&thought);
    assert!(matches!(events.as_slice(), [StreamEvent::Assistant(_)]));
    assert_eq!(thinking, ThoughtText::parse("thinking").map(Thought::Chunk));
    let second = json!({"sessionUpdate":"agent_message_chunk","messageId":"b","content":{"type":"text","text":"second"}});
    let (events, thinking) = stream.chat_update(&second);
    assert!(events.is_empty());
    assert_eq!(thinking, Some(Thought::End));
    let (_, thinking) = stream.chat_update(&thought);
    assert_eq!(thinking, ThoughtText::parse("thinking").map(Thought::Chunk));
    let (events, thinking) =
        stream.chat_update(&json!({"sessionUpdate":"tool_call","toolCallId":"t","name":"Read"}));
    assert!(matches!(events.first(), Some(StreamEvent::Assistant(_))));
    assert_eq!(thinking, Some(Thought::End));
}

#[test]
fn thinking_ignores_controls_non_text_and_terminal_updates() {
    let mut stream = AgyStream::default();
    assert_eq!(
        stream
            .chat_update(&update("agent_thought_chunk", "\u{1b}\r"))
            .1,
        None
    );
    assert_eq!(stream.chat_update(&json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"image","text":"hidden"}})).1, None);
    assert_eq!(
        stream
            .chat_update(&json!({"sessionUpdate":"usage_update","used":42}))
            .1,
        None
    );
}
