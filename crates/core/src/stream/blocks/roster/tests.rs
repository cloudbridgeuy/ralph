use super::{parse_roster, Roster};
use serde_json::{json, Value};

#[test]
fn roster_matches_workers_text() {
    let text = "A claude - worker/A Reading the tests. · 5m ago\nB codex permission requests=req1,req2 worker/B ?\nC claude blocked worker/C -\nD claude idle worker/D done · 1m ago";
    let roster = parse_roster(text).expect("valid roster");
    assert_eq!(roster.rows()[1].state.unwrap().as_str(), "permission");
    assert_eq!(roster.rows()[2].state.unwrap().as_str(), "blocked");
    let wire = serde_json::to_value(&roster).expect("serialize roster");
    assert_eq!(wire["rows"].as_array().unwrap().len(), 3);
    assert_eq!(wire["omitted"], 1);
    let shown = wire.to_string();
    for expected in [
        "Reading the tests. · 5m ago",
        "req1,req2",
        "blocked",
        "?",
        "-",
    ] {
        assert!(shown.contains(expected), "{shown}");
    }
    let empty = serde_json::to_value(parse_roster("no workers").unwrap()).unwrap();
    assert_eq!(empty["rows"], json!([]));
    assert_eq!(empty["omitted"], 0);
    assert!(parse_roster("").is_none());
}

#[test]
fn bad_rows_never_invent_counts() {
    let valid =
        "A claude idle worker/A -\nB codex busy worker/B ?\nC claude gone worker/C done · 1m ago";
    for suffix in [
        "D claude mystery worker/D -",
        "D unknown idle worker/D -",
        "D claude idle worker/wrong -",
        "D claude idle requests=a,,b worker/D -",
        "D claude idle worker/D",
        "D claude idle worker/D bad\u{1b}report",
    ] {
        assert!(
            parse_roster(&format!("{valid}\n{suffix}")).is_none(),
            "{suffix}"
        );
    }
    let long = "x".repeat(257);
    assert!(parse_roster(&format!("{long} claude idle worker/{long} -")).is_none());
    assert!(parse_roster(&format!("A claude idle requests={long} worker/A -")).is_none());
    let roster = parse_roster(valid).unwrap();
    let wire = serde_json::to_value(roster).unwrap();
    assert!(serde_json::from_value::<Roster>(wire.clone()).is_ok());
    let mut too_few = wire.clone();
    too_few["rows"].as_array_mut().unwrap().pop();
    too_few["omitted"] = json!(1);
    assert!(serde_json::from_value::<Roster>(too_few).is_err());
    let mut too_many = wire.clone();
    let row = too_many["rows"][0].clone();
    too_many["rows"].as_array_mut().unwrap().push(row);
    assert!(serde_json::from_value::<Roster>(too_many).is_err());
    let mut overflow = wire;
    overflow["omitted"] = Value::from(u64::MAX);
    assert!(serde_json::from_value::<Roster>(overflow).is_err());
}

#[test]
fn the_roster_accepts_in_place() {
    let roster = parse_roster("A codex busy in-place Reading\nB claude idle unknown -").unwrap();
    assert_eq!(roster.rows()[0].report.to_string(), "in-place · Reading");
    assert_eq!(roster.rows()[1].report.to_string(), "unknown · -");
    assert!(parse_roster("A codex busy shared -").is_none());
}
