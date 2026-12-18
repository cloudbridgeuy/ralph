use super::*;

fn worker_result(content: &str) -> Value {
    json!({"type":"tool_result","tool_name":"mcp__ralph-chat__close_worker","is_error":true,"result_type":"worker","reply":{"op":"close","id":"w1","content":content}})
}

#[test]
fn worker_turn_round_trips_and_clips_utf8() {
    let value = worker_result("refused");
    let block: OutputBlock = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(&block).unwrap(), value);
    let line = encode_frame(3, &turn_frame(TurnEvent::Blocks(vec![block])));
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap(),
        json!({"v":19,"id":3,"body":{"type":"turn","event":{"Blocks":[value]}}})
    );
    let decoded = decode_frame::<ServerMsg>(&line).unwrap();
    assert_eq!(
        serde_json::to_value(decoded.body).unwrap()["event"]["Blocks"][0],
        value
    );

    let block: OutputBlock =
        serde_json::from_value(worker_result(&"é".repeat(MAX_FRAME_BYTES))).unwrap();
    let line = encode_frame(4, &turn_frame(TurnEvent::Blocks(vec![block])));
    assert!(line.len() <= MAX_FRAME_BYTES);
    let decoded = decode_frame::<ServerMsg>(&line).unwrap();
    let value = serde_json::to_value(decoded.body).unwrap();
    let block = &value["event"]["Blocks"][0];
    assert_eq!(block["is_error"], true);
    assert_eq!(block["reply"]["op"], "close");
    assert_eq!(block["reply"]["id"], "w1");
    assert!(block["reply"]["content"].as_str().unwrap().ends_with('…'));
}

#[test]
fn worker_result_wire_rejects_invalid_nested_data() {
    let valid = worker_result("refused");
    for (field, value) in [
        ("id", json!("bad id")),
        ("op", json!("bad")),
        ("extra", json!(true)),
    ] {
        let mut invalid = valid.clone();
        invalid["reply"][field] = value;
        assert!(
            serde_json::from_value::<OutputBlock>(invalid.clone()).is_err(),
            "{field}"
        );
        let frame =
            json!({"v":19,"id":3,"body":{"type":"turn","event":{"Blocks":[invalid]}}}).to_string();
        assert!(decode_frame::<ServerMsg>(&frame).is_err(), "{field}");
    }
    for field in ["reply", "result_type"] {
        let mut invalid = valid.clone();
        invalid.as_object_mut().unwrap().remove(field);
        assert!(
            serde_json::from_value::<OutputBlock>(invalid.clone()).is_err(),
            "{field}"
        );
        let frame =
            json!({"v":19,"id":3,"body":{"type":"turn","event":{"Blocks":[invalid]}}}).to_string();
        assert!(decode_frame::<ServerMsg>(&frame).is_err(), "{field}");
    }
    let mut invalid = valid;
    invalid["result_type"] = json!("unknown");
    assert!(serde_json::from_value::<OutputBlock>(invalid.clone()).is_err());
    let frame =
        json!({"v":19,"id":3,"body":{"type":"turn","event":{"Blocks":[invalid]}}}).to_string();
    assert!(decode_frame::<ServerMsg>(&frame).is_err());
}

#[test]
fn worker_call_frame_rejects_invalid_nested_data() {
    let valid = json!({"type":"tool_invocation","tool_name":"mcp__ralph-chat__close_worker","invocation_type":"worker","call":{"action":"close","id":"w1","mode":"normal"}});
    let block: OutputBlock = serde_json::from_value(valid.clone()).unwrap();
    let line = encode_frame(3, &turn_frame(TurnEvent::Blocks(vec![block])));
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap()["body"]["event"]["Blocks"][0],
        valid
    );
    assert!(decode_frame::<ServerMsg>(&line).is_ok());
    for field in ["call", "invocation_type"] {
        let mut invalid = valid.clone();
        invalid.as_object_mut().unwrap().remove(field);
        assert!(serde_json::from_value::<OutputBlock>(invalid.clone()).is_err());
        let frame =
            json!({"v":19,"id":3,"body":{"type":"turn","event":{"Blocks":[invalid]}}}).to_string();
        assert!(decode_frame::<ServerMsg>(&frame).is_err());
    }
    for (field, value) in [
        ("action", json!("bad")),
        ("mode", json!("bad")),
        ("id", json!("bad id")),
    ] {
        let mut invalid = valid.clone();
        invalid["call"][field] = value;
        assert!(serde_json::from_value::<OutputBlock>(invalid.clone()).is_err());
        let frame =
            json!({"v":19,"id":3,"body":{"type":"turn","event":{"Blocks":[invalid]}}}).to_string();
        assert!(decode_frame::<ServerMsg>(&frame).is_err());
    }
}

#[test]
fn typed_spawn_frames_require_v18() {
    assert_eq!(VERSION, 19);
    let value = json!({"type":"tool_invocation","tool_name":"mcp__ralph-chat__spawn_worker","invocation_type":"worker","call":{"action":"spawn","id":"w","harness":"claude","model":null,"phase":null,"task":"read","ticket":null,"target":{"mode":"auto","repo":null}}});
    let block: OutputBlock = serde_json::from_value(value.clone()).unwrap();
    let line = encode_frame(3, &turn_frame(TurnEvent::Blocks(vec![block])));
    let mut frame: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(frame["body"]["event"]["Blocks"][0], value);
    assert!(decode_frame::<ServerMsg>(&line).is_ok());
    frame["v"] = 17.into();
    assert!(decode_frame::<ServerMsg>(&frame.to_string()).is_err());
}
