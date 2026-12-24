use super::*;
use serde_json::{json, Value};

fn evidence() -> Evidence {
    Evidence {
        before: "base".into(),
        after: "revision".into(),
        files: vec![SourceFile {
            path: "src/example.rs".into(),
            before: Some("  old\n".into()),
            after: Some("  new\n".into()),
        }],
        log_ids: vec![1, 2],
        brief: BriefNotice::Missing,
    }
}

fn card(title: &str) -> Value {
    json!({
        "title": title,
        "passage": "A connected explanation.",
        "path": "src/example.rs",
        "hunk": 1,
        "before": {"first": 1, "lines": ["  old\n"]},
        "after": {"first": 1, "lines": ["  new\n"]}
    })
}

fn story() -> Value {
    json!({
        "setup": card("Setup"),
        "middle": [card("First"), card("Second"), card("Third")],
        "conclusion": {
            "card": card("Conclusion"),
            "now": "The change is in place.",
            "tests": [1, 2],
            "gap": "A case remains unchecked.",
            "risk": "That case may fail."
        }
    })
}

#[test]
fn every_bad_side_path_line_or_quote_rejects_all() {
    let evidence = evidence();
    let valid = story();
    assert!(check(&valid.to_string(), &evidence).is_ok());
    let mut invalid = Vec::new();
    for (field, value) in [
        ("path", json!("../src/example.rs")),
        ("path", json!("src/missing.rs")),
        ("hunk", json!(0)),
        ("hunk", json!(2)),
        ("before", Value::Null),
        ("after", Value::Null),
        ("before", json!({"first": 0, "lines": ["  old\n"]})),
        ("before", json!({"first": 2, "lines": ["  old\n"]})),
        ("after", json!({"first": 1, "lines": ["  new"]})),
        ("after", json!({"first": 1, "lines": ["new\n"]})),
        ("after", json!({"first": 1, "lines": []})),
        ("extra", json!(true)),
    ] {
        let mut candidate = valid.clone();
        candidate["middle"][1][field] = value;
        invalid.push(candidate);
    }
    let mut bad_log = valid.clone();
    bad_log["conclusion"]["tests"] = json!([3]);
    invalid.push(bad_log);
    let mut no_middle = valid.clone();
    no_middle["middle"] = json!([]);
    invalid.push(no_middle);
    let mut unknown = valid.clone();
    unknown["unexpected"] = json!(true);
    invalid.push(unknown);
    for candidate in invalid {
        assert!(
            check(&candidate.to_string(), &evidence).is_err(),
            "{candidate}"
        );
    }
}

#[test]
fn unknown_tests_never_show_green() {
    let mut raw = story();
    raw["conclusion"]["tests"] = json!("unknown");
    let bundle = check(&raw.to_string(), &evidence()).unwrap();
    let encoded = bundle.encode();
    let decoded = CheckedBundle::decode(&encoded).unwrap();
    let value: Value = serde_json::from_str(&decoded.encode()).unwrap();
    assert_eq!(value["story"]["conclusion"]["tests"], "unknown");
    let mut tampered = value;
    tampered["story"]["setup"]["after"]["lines"][0] = json!("forged\n");
    assert!(CheckedBundle::decode(&tampered.to_string()).is_err());
}
