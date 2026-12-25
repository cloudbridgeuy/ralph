use super::*;
use ralph_core::chat_pair::PairId;
use ralph_core::serve_remote::{version_mismatch_server, FrameError};
use serde_json::json;

fn otter() -> PairId {
    PairId::parse("calm-otter").unwrap()
}

#[test]
fn steer_round_trips_on_the_wire() {
    let steer = ClientMsg::Steer {
        pair: otter(),
        to: SteerTo::Thread {
            name: ThreadRef::parse("side").unwrap(),
        },
    };
    let line = encode_frame(3, &steer);
    let frame: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(
        frame,
        json!({"v": 22, "id": 3, "body": {"type": "steer", "pair": "calm-otter", "to": {"to": "thread", "name": "side"}}})
    );
    assert_eq!(decode_frame::<ClientMsg>(&line).unwrap().body, steer);
    let main = ClientMsg::Steer {
        pair: otter(),
        to: SteerTo::Main,
    };
    assert_eq!(
        decode_frame::<ClientMsg>(&encode_frame(4, &main))
            .unwrap()
            .body,
        main
    );
    let refused = ServerMsg::SteerRefused {
        refused: SteerRefused::NoPrompt { pair: otter() },
    };
    let decoded = decode_frame::<ServerMsg>(&encode_frame(3, &refused)).unwrap();
    assert!(matches!(
        decoded.body,
        ServerMsg::SteerRefused {
            refused: SteerRefused::NoPrompt { pair }
        } if pair == otter()
    ));
}

#[test]
fn a_v21_client_on_a_v22_serve_is_refused_with_a_clear_message() {
    let hello = r#"{"v":21,"id":1,"body":{"type":"hello","proto":21}}"#;
    let Err(FrameError::VersionMismatch { got, expected }) = decode_frame::<ClientMsg>(hello)
    else {
        panic!("a v21 frame must be refused");
    };
    assert_eq!(
        version_mismatch_server(got, expected),
        "Protocol version mismatch: client speaks v21, ralph serve speaks v22. Update or restart ralph so both hosts run the same version."
    );
    assert!(matches!(
        hello_reply(21),
        ServerMsg::Error { message } if message.contains("client speaks v21, ralph serve speaks v22")
    ));
}
