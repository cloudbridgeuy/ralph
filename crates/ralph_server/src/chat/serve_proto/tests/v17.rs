use super::*;
use ralph_core::chat_thread::{ThreadId, ThreadLabel};
use serde_json::json;

#[test]
fn a_follow_request_round_trips() {
    let line = encode_frame(4, &ClientMsg::Follow);
    let frame: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(frame, json!({"v": 18, "id": 4, "body": {"type": "follow"}}));
    let decoded = decode_frame::<ClientMsg>(&line).unwrap().body;
    assert!(matches!(decoded, ClientMsg::Follow));
}

#[test]
fn a_following_frame_names_the_thread_or_main() {
    let main = serde_json::to_value(ServerMsg::Following { thread: None }).unwrap();
    assert_eq!(main, json!({"type": "following", "thread": null}));
    let side = ServerMsg::Following {
        thread: Some(ThreadLabel::of(&ThreadId::parse("auth").unwrap())),
    };
    let decoded = decode_frame::<ServerMsg>(&encode_frame(9, &side)).unwrap();
    assert_eq!(decoded.id, 9);
    assert!(matches!(
        decoded.body,
        ServerMsg::Following { thread: Some(label) } if label.as_str() == "auth"
    ));
}
