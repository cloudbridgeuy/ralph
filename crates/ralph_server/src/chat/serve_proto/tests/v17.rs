use super::*;
use ralph_core::chat_pair::{LastTurn, ThreadFacts, WorkerCount};
use ralph_core::chat_thread::{ThreadId, ThreadLabel};
use serde_json::json;

#[test]
fn a_follow_request_round_trips() {
    let line = encode_frame(4, &ClientMsg::Follow);
    let frame: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(frame, json!({"v": 21, "id": 4, "body": {"type": "follow"}}));
    let decoded = decode_frame::<ClientMsg>(&line).unwrap().body;
    assert!(matches!(decoded, ClientMsg::Follow));
}

#[test]
fn a_following_frame_names_the_thread_or_main() {
    let main = serde_json::to_value(ServerMsg::Following {
        thread: None,
        facts: None,
    })
    .unwrap();
    assert_eq!(main, json!({"type": "following", "thread": null}));
    let side = ServerMsg::Following {
        thread: Some(ThreadLabel::of(&ThreadId::parse("auth").unwrap())),
        facts: None,
    };
    let decoded = decode_frame::<ServerMsg>(&encode_frame(9, &side)).unwrap();
    assert_eq!(decoded.id, 9);
    assert!(matches!(
        decoded.body,
        ServerMsg::Following { thread: Some(label), .. } if label.as_str() == "auth"
    ));
}

#[test]
fn a_prompt_pane_shows_a_screen_to_its_output_panes_and_learns_how_many_follow() {
    let show = ClientMsg::Show {
        pair: ralph_core::chat_pair::PairId::parse("calm-otter").unwrap(),
        screen: WireScreen {
            text: "No live workers.".into(),
            styled: "No live workers.".into(),
            title: None,
        },
        shows: Shows::Question,
    };
    let frame: serde_json::Value = serde_json::from_str(&encode_frame(3, &show)).unwrap();
    assert_eq!(frame["body"]["type"], "show");
    assert_eq!(frame["body"]["pair"], "calm-otter");
    assert_eq!(frame["body"]["shows"], "question");
    let plain = r#"{"v":21,"id":3,"body":{"type":"show","pair":"calm-otter","screen":{"text":"a","styled":"a"}}}"#;
    let decoded = decode_frame::<ClientMsg>(plain).unwrap().body;
    assert!(matches!(
        decoded,
        ClientMsg::Show {
            shows: Shows::Result,
            ..
        }
    ));
    let shown = serde_json::to_value(ServerMsg::Shown { outputs: 2 }).unwrap();
    assert_eq!(shown, json!({"type": "shown", "outputs": 2}));
}

#[test]
fn following_without_facts_reads_as_none_and_none_is_not_written() {
    let old = format!(r#"{{"v":{VERSION},"id":2,"body":{{"type":"following","thread":"auth"}}}}"#);
    let decoded = decode_frame::<ServerMsg>(&old).unwrap().body;
    assert!(matches!(
        decoded,
        ServerMsg::Following {
            thread: Some(_),
            facts: None
        }
    ));
    let bare = ServerMsg::Following {
        thread: None,
        facts: None,
    };
    let written = serde_json::to_value(bare).unwrap();
    assert_eq!(written, json!({"type": "following", "thread": null}));
    let facts = ThreadFacts {
        last: LastTurn::Running,
        workers: WorkerCount {
            running: 2,
            blocked: 1,
        },
        unread: 3,
    };
    let full = ServerMsg::Following {
        thread: None,
        facts: Some(facts.clone()),
    };
    let decoded = decode_frame::<ServerMsg>(&encode_frame(5, &full))
        .unwrap()
        .body;
    assert!(matches!(decoded, ServerMsg::Following { facts: Some(read), .. } if read == facts));
}
