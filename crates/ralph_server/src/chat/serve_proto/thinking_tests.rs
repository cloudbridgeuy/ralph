use super::{decode_frame, encode_frame, hello_reply, ServerMsg, VERSION};
use ralph_core::chat_thinking::{Thought, ThoughtText};
use ralph_core::turn_event::TurnEvent;

#[test]
fn thinking_frame_round_trips_and_rejects_old_versions() -> Result<(), Box<dyn std::error::Error>> {
    let text = ThoughtText::parse("hello 世界").ok_or("empty thought")?;
    let frame = ServerMsg::Turn {
        event: TurnEvent::Thinking(Thought::Chunk(text)),
    };
    let encoded = encode_frame(42, &frame);
    let decoded = decode_frame::<ServerMsg>(&encoded)?;
    assert_eq!(decoded.id, 42);
    assert!(
        matches!(decoded.body, ServerMsg::Turn { event: TurnEvent::Thinking(Thought::Chunk(decoded)) } if decoded.as_str() == "hello 世界")
    );
    assert!(matches!(hello_reply(VERSION - 1), ServerMsg::Error { .. }));
    let old = encoded.replacen(
        &format!("\"v\":{VERSION}"),
        &format!("\"v\":{}", VERSION - 1),
        1,
    );
    assert!(decode_frame::<ServerMsg>(&old).is_err());
    Ok(())
}
