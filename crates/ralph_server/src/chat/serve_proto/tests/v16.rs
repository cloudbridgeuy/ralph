use super::*;
use ralph_core::chat_pair::{PairFacts, PairId, PairRole, PairSeat};
use serde_json::json;

#[test]
fn a_pair_claim_round_trips_for_both_roles() {
    for (role, wire) in [(PairRole::Prompt, "prompt"), (PairRole::Output, "output")] {
        let seat = PairSeat {
            id: PairId::parse("calm-otter").unwrap(),
            role,
        };
        let line = encode_frame(4, &ClientMsg::Pair(seat.clone()));
        let frame: serde_json::Value = serde_json::from_str(&line).unwrap();
        let body = json!({"type": "pair", "id": "calm-otter", "role": wire});
        assert_eq!(frame, json!({"v": 17, "id": 4, "body": body}));
        let decoded = decode_frame::<ClientMsg>(&line).unwrap().body;
        assert!(matches!(decoded, ClientMsg::Pair(got) if got == seat));
    }
}

#[test]
fn a_pair_claim_with_a_bad_id_does_not_decode() {
    let line = r#"{"v":17,"id":4,"body":{"type":"pair","id":"Calm Otter","role":"prompt"}}"#;
    assert!(decode_frame::<ClientMsg>(line).is_err());
}

#[test]
fn the_bar_carries_pair_facts_only_when_they_are_set() {
    let plain = Bar::default();
    let bare = serde_json::to_value(&plain).unwrap();
    assert_eq!(bare.get("pair"), None);
    assert_eq!(serde_json::from_value::<Bar>(bare).unwrap(), plain);
    let mut paired = Bar::default();
    paired.pair = Some(PairFacts {
        id: PairId::parse("calm-otter").unwrap(),
        outputs: 2,
    });
    let wire = serde_json::to_value(&paired).unwrap();
    assert_eq!(wire["pair"], json!({"id": "calm-otter", "outputs": 2}));
    assert_eq!(serde_json::from_value::<Bar>(wire).unwrap(), paired);
}
