use super::*;
use serde_json::json;

#[test]
fn watch_modes_round_trip() {
    for (mode, wire) in [
        (WatchMode::Observe, json!("observe")),
        (
            WatchMode::Rebind {
                request: 7,
                from: TurnCursor(3),
            },
            json!({"rebind": {"request": 7, "from": 3}}),
        ),
    ] {
        let thread = Some(tref("side"));
        let line = encode_frame(1, &ClientMsg::Watch { thread, mode });
        let frame: serde_json::Value = serde_json::from_str(&line).unwrap();
        let body = json!({"type": "watch", "thread": "side", "mode": wire});
        assert_eq!(frame, json!({"v": 18, "id": 1, "body": body}));
        let decoded = decode_frame::<ClientMsg>(&line).unwrap().body;
        assert!(matches!(decoded, ClientMsg::Watch { mode: got, .. } if got == mode));
    }
}

#[test]
fn only_frames_of_the_turn_log_count() {
    use ralph_core::chat_thinking::Thought;
    let turn = |event| ServerMsg::Turn { event };
    let notice = ServerMsg::Notice { text: "n".into() };
    let logged = [turn(TurnEvent::Warning("w".into())), notice];
    assert!(logged.iter().all(ServerMsg::counts));
    let line = "next".to_string();
    let others = [
        turn(TurnEvent::Thinking(Thought::End)),
        ServerMsg::Prefill { line: line.clone() },
        ServerMsg::Hold { line },
        ServerMsg::Unanswered,
        ServerMsg::TurnDone,
    ];
    assert!(!others.iter().any(ServerMsg::counts));
}

#[test]
fn hold_frames_round_trip() {
    let hold_id = HoldId(std::num::NonZeroU64::MIN);
    let thread = Some(tref("side"));
    let number = ResumeNumber(2);
    let resume = ClientMsg::HoldResume {
        thread,
        hold_id,
        number,
    };
    let ask = encode_frame(1, &resume);
    let frame: serde_json::Value = serde_json::from_str(&ask).unwrap();
    let body = json!({"type": "hold_resume", "thread": "side", "hold_id": 1, "number": 2});
    assert_eq!(frame["body"], body);
    let decoded = decode_frame::<ClientMsg>(&ask).unwrap().body;
    assert_eq!(decoded, resume);
    let end = encode_frame(1, &ClientMsg::HoldEnd);
    let frame: serde_json::Value = serde_json::from_str(&end).unwrap();
    assert_eq!(frame["body"], json!({"type": "hold_end"}));
    let told = encode_frame(1, &ServerMsg::Holding { hold_id });
    let decoded = decode_frame::<ServerMsg>(&told).unwrap().body;
    assert!(matches!(decoded, ServerMsg::Holding { hold_id: got } if got == hold_id));
    let report = HoldReport::Read;
    let gone = encode_frame(1, &ServerMsg::HoldGone { report });
    let frame: serde_json::Value = serde_json::from_str(&gone).unwrap();
    assert_eq!(
        frame["body"],
        json!({"type": "hold_gone", "report": "read"})
    );
    let decoded = decode_frame::<ServerMsg>(&gone).unwrap().body;
    assert!(matches!(decoded, ServerMsg::HoldGone { report: got } if got == report));
}
