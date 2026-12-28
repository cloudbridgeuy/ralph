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
        logs: vec![
            TestLog {
                id: 1,
                name: "focused test".into(),
                outcome: TestOutcome::Passed,
            },
            TestLog {
                id: 2,
                name: "workspace test".into(),
                outcome: TestOutcome::Failed,
            },
        ],
        brief: BriefNotice::Missing,
    }
}

fn card(title: &str) -> Value {
    json!({
        "title": title,
        "passage": "A connected explanation.",
        "path": "src/example.rs",
        "hunk": 1,
        "before": {"first": 1, "last": 1},
        "after": {"first": 1, "last": 1}
    })
}

fn story() -> Value {
    json!({
        "title": "Review release notes before publishing",
        "description": "See which wording reviewers will read before the release goes out.",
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
        ("before", json!({"first": 0, "last": 1})),
        ("before", json!({"first": 2, "last": 2})),
        ("after", json!({"first": 1, "last": 2})),
        ("after", json!({"first": 2, "last": 1})),
        (
            "after",
            json!({"first": 1, "last": 1, "lines": ["  new\n"]}),
        ),
        ("after", json!({"first": 1, "lines": ["  new\n"]})),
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
    let mut tampered = value.clone();
    tampered["story"]["setup"]["after"]["lines"][0] = json!("forged\n");
    assert!(CheckedBundle::decode(&tampered.to_string()).is_err());
    for lines in [json!(["  new"]), json!(["new\n"]), json!([])] {
        let mut tampered = value.clone();
        tampered["story"]["setup"]["after"]["lines"] = lines;
        assert!(CheckedBundle::decode(&tampered.to_string()).is_err());
    }
}

#[test]
fn checked_test_logs_preserve_names_and_outcomes_and_reject_invalid_evidence() {
    let raw = story().to_string();
    let checked = check(&raw, &evidence()).unwrap();
    let decoded = CheckedBundle::decode(&checked.encode()).unwrap();
    let value: Value = serde_json::from_str(&decoded.encode()).unwrap();
    assert_eq!(
        value["evidence"]["logs"],
        json!([
            {"id": 1, "name": "focused test", "outcome": "Passed"},
            {"id": 2, "name": "workspace test", "outcome": "Failed"}
        ])
    );
    let mut missing = story();
    missing["conclusion"]["tests"] = json!([3]);
    assert!(check(&missing.to_string(), &evidence()).is_err());
    for name in ["", "   ", "bad\nname", "bad\u{1b}name"] {
        let mut invalid = evidence();
        invalid.logs[0].name = name.into();
        assert!(check(&raw, &invalid).is_err(), "{name:?}");
    }
    let mut duplicate = evidence();
    duplicate.logs[1].id = duplicate.logs[0].id;
    assert!(check(&raw, &duplicate).is_err());
    let mut zero = evidence();
    zero.logs[0].id = 0;
    assert!(check(&raw, &zero).is_err());
    let mut tampered = value;
    tampered["evidence"]["logs"][1]["id"] = json!(1);
    assert!(CheckedBundle::decode(&tampered.to_string()).is_err());
}

#[test]
fn card_rejections_explain_the_specific_failure_safely() {
    let cases = [
        (
            "title",
            json!(""),
            "card 3: title is empty (limit 100 characters)",
        ),
        (
            "title",
            json!("x".repeat(101)),
            "card 3: title exceeds 100 characters",
        ),
        (
            "title",
            json!("bad\u{1b}title"),
            "card 3: title contains control characters",
        ),
        (
            "passage",
            json!(" "),
            "card 3: passage is empty (limit 600 characters)",
        ),
        (
            "passage",
            json!("x".repeat(601)),
            "card 3: passage exceeds 600 characters",
        ),
        (
            "passage",
            json!("bad\tpassage"),
            "card 3: passage contains control characters",
        ),
        ("title", json!("Setup"), "card 3: duplicate title"),
        ("path", json!("src/missing.rs"), "card 3: unknown path"),
        ("path", json!("\u{1b}[31m"), "card 3: unknown path"),
        ("hunk", json!(2), "card 3: unknown change 2"),
        (
            "before",
            json!({"first": 2, "last": 1}),
            "card 3: before lines 2-1 are reversed",
        ),
        (
            "before",
            json!({"first": 1, "last": 2}),
            "card 3: before lines 1-2 are outside change 1 (1-1)",
        ),
        (
            "before",
            Value::Null,
            "card 3: before is null for a nonempty change",
        ),
    ];
    for (field, value, expected) in cases {
        let mut candidate = story();
        candidate["middle"][1][field] = value;
        let error = check(&candidate.to_string(), &evidence())
            .unwrap_err()
            .to_string();
        assert_eq!(error, expected);
        assert!(!error.chars().any(char::is_control));
    }
    let mut valid = story();
    valid["middle"][1]["title"] = json!("x".repeat(100));
    valid["middle"][1]["passage"] = json!("x".repeat(600));
    assert!(check(&valid.to_string(), &evidence()).is_ok());
}

#[test]
fn empty_change_sides_require_null() {
    let mut input = evidence();
    input.files[0].before = Some(String::new());
    let mut candidate = story();
    candidate["setup"]["before"] = Value::Null;
    for card in candidate["middle"].as_array_mut().unwrap() {
        card["before"] = Value::Null;
    }
    candidate["conclusion"]["card"]["before"] = Value::Null;
    assert!(check(&candidate.to_string(), &input).is_ok());
    candidate["middle"][1]["before"] = json!({"first": 1, "last": 1});
    assert_eq!(
        check(&candidate.to_string(), &input)
            .unwrap_err()
            .to_string(),
        "card 3: before range supplied for an empty change"
    );
}

#[test]
fn checked_ranges_preserve_crlf_and_missing_final_newline() {
    let mut input = evidence();
    input.files[0].before = Some("old\r\nlast old".into());
    input.files[0].after = Some("new\r\nlast new".into());
    let mut candidate = story();
    candidate["setup"]["before"] = json!({"first": 1, "last": 2});
    candidate["setup"]["after"] = json!({"first": 1, "last": 2});
    let bundle = check(&candidate.to_string(), &input).unwrap();
    let decoded = CheckedBundle::decode(&bundle.encode()).unwrap();
    let value: Value = serde_json::from_str(&decoded.encode()).unwrap();
    assert_eq!(
        value["story"]["setup"]["before"]["lines"],
        json!(["old\r\n", "last old"])
    );
    assert_eq!(
        value["story"]["setup"]["after"]["lines"],
        json!(["new\r\n", "last new"])
    );
    let mut tampered = value;
    tampered["story"]["setup"]["after"]["lines"][1] = json!("last new\n");
    assert!(CheckedBundle::decode(&tampered.to_string()).is_err());
}

#[test]
fn rejected_seven_card_story_uses_verified_source_lines() {
    let story: Value = serde_json::from_str(include_str!("regression.json")).unwrap();
    let source = |path: &str, length: usize, changes: &[(usize, usize, usize)]| {
        let before: Vec<String> = (1..=length)
            .map(|line| format!("unchanged {line}\n"))
            .collect();
        let mut after = before.clone();
        for &(first, old_count, new_count) in changes.iter().rev() {
            let lines = (0..new_count).map(|offset| {
                if path == "crates/ralph/src/config/check.rs" && first == 133 && offset == 21 {
                    "    }\n".to_owned()
                } else {
                    format!("changed {first} {offset}\n")
                }
            });
            after.splice(first - 1..first - 1 + old_count, lines);
        }
        SourceFile {
            path: path.into(),
            before: Some(before.concat()),
            after: Some(after.concat()),
        }
    };
    let evidence = Evidence {
        before: "base".into(),
        after: "revision".into(),
        files: vec![
            source(
                "crates/ralph/src/config/check.rs",
                139,
                &[
                    (29, 0, 12),
                    (39, 0, 9),
                    (85, 1, 1),
                    (98, 1, 2),
                    (133, 0, 45),
                ],
            ),
            source(
                "crates/ralph/src/config/command.rs",
                174,
                &[
                    (1, 0, 1),
                    (38, 1, 6),
                    (45, 7, 7),
                    (72, 1, 1),
                    (80, 2, 2),
                    (104, 0, 1),
                    (168, 0, 29),
                ],
            ),
            source("docs/configuration.md", 635, &[(628, 1, 1)]),
        ],
        logs: [4, 5, 10, 12, 13]
            .into_iter()
            .map(|id| TestLog {
                id,
                name: format!("test {id}"),
                outcome: TestOutcome::Passed,
            })
            .collect(),
        brief: BriefNotice::Missing,
    };
    let bundle = check(&story.to_string(), &evidence).unwrap();
    let decoded = CheckedBundle::decode(&bundle.encode()).unwrap();
    let value: Value = serde_json::from_str(&decoded.encode()).unwrap();
    assert_eq!(value["story"]["middle"].as_array().unwrap().len(), 5);
    assert_eq!(value["story"]["middle"][4]["after"]["first"], 155);
    assert_eq!(
        value["story"]["middle"][4]["after"]["lines"]
            .as_array()
            .unwrap()
            .len(),
        22
    );
    assert_eq!(value["story"]["middle"][4]["after"]["lines"][21], "    }\n");
    for (actual, expected) in std::iter::once((&value["story"]["setup"], &story["setup"]))
        .chain(
            value["story"]["middle"]
                .as_array()
                .unwrap()
                .iter()
                .zip(story["middle"].as_array().unwrap()),
        )
        .chain(std::iter::once((
            &value["story"]["conclusion"]["card"],
            &story["conclusion"]["card"],
        )))
    {
        assert_eq!(actual["title"], expected["title"]);
        assert_eq!(actual["path"], expected["path"]);
        assert_eq!(actual["hunk"], expected["hunk"]);
    }
}

#[test]
fn writer_error_broken_json() {
    let error = check("{", &evidence()).unwrap_err().to_string();
    assert!(
        error.contains("EOF while parsing an object at line 1 column 1"),
        "{error}"
    );
}

#[test]
fn writer_error_missing_conclusion() {
    let mut candidate = story();
    candidate.as_object_mut().unwrap().remove("conclusion");
    let error = check(&candidate.to_string(), &evidence())
        .unwrap_err()
        .to_string();
    assert!(error.contains("missing field `conclusion`"), "{error}");
}

#[test]
fn writer_error_two_middle_cards() {
    let mut candidate = story();
    candidate["middle"] = json!([card("First"), card("Second")]);
    let error = check(&candidate.to_string(), &evidence())
        .unwrap_err()
        .to_string();
    assert!(error.contains('2') && error.contains("3-10"), "{error}");
}

#[test]
fn writer_error_eleven_middle_cards() {
    let mut candidate = story();
    candidate["middle"] = json!((0..11)
        .map(|i| card(&format!("Card {i}")))
        .collect::<Vec<_>>());
    let error = check(&candidate.to_string(), &evidence())
        .unwrap_err()
        .to_string();
    assert!(error.contains("11") && error.contains("3-10"), "{error}");
}

#[test]
fn writer_error_card_unknown_field() {
    let mut candidate = story();
    candidate["middle"][1]["extra"] = json!(true);
    let error = check(&candidate.to_string(), &evidence())
        .unwrap_err()
        .to_string();
    assert!(
        error.starts_with("card 3: ") && error.contains("unknown field `extra`"),
        "{error}"
    );
}

#[test]
fn writer_error_card_legacy_lines() {
    let mut candidate = story();
    candidate["middle"][1]["after"]["lines"] = json!(["new"]);
    let error = check(&candidate.to_string(), &evidence())
        .unwrap_err()
        .to_string();
    assert!(
        error.starts_with("card 3: ") && error.contains("unknown field `lines`"),
        "{error}"
    );
}

#[test]
fn writer_error_card_missing_field() {
    let mut candidate = story();
    candidate["middle"][1]
        .as_object_mut()
        .unwrap()
        .remove("title");
    let error = check(&candidate.to_string(), &evidence())
        .unwrap_err()
        .to_string();
    assert!(
        error.starts_with("card 3: ") && error.contains("missing field `title`"),
        "{error}"
    );
}

#[test]
fn writer_error_card_wrong_type() {
    let mut candidate = story();
    candidate["middle"][1]["title"] = json!(42);
    let error = check(&candidate.to_string(), &evidence())
        .unwrap_err()
        .to_string();
    assert!(
        error.starts_with("card 3: ") && error.contains("invalid type: integer"),
        "{error}"
    );
}

#[test]
fn writer_error_hostile_unknown_field() {
    let mut candidate = story();
    let key = format!("\u{1b}\n{}", "x".repeat(300));
    candidate["middle"][1][&key] = json!(true);
    let error = check(&candidate.to_string(), &evidence())
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("card 3: "), "{error}");
    assert!(
        error.chars().count() <= 200 && !error.chars().any(char::is_control),
        "{error:?}"
    );
}

#[test]
fn writer_error_duplicate_card_field() {
    let raw = story().to_string().replacen(
        "\"title\":\"Second\"",
        "\"title\":\"Second\",\"title\":\"Duplicate\"",
        1,
    );
    assert!(check(&raw, &evidence()).is_err());
}

#[test]
fn formatted_fields_accept_line_feeds_and_enforce_controls_and_limits() {
    for field in ["passage", "now", "gap", "risk"] {
        let set = |value: &mut Value, text: String| {
            if field == "passage" {
                value["setup"][field] = json!(text);
            } else {
                value["conclusion"][field] = json!(text);
            }
        };
        let mut valid = story();
        set(&mut valid, format!("**{}**\n`x`", "x".repeat(592)));
        let checked = check(&valid.to_string(), &evidence()).unwrap();
        assert!(CheckedBundle::decode(&checked.encode()).is_ok());
        let mut encoded: Value = serde_json::from_str(&checked.encode()).unwrap();
        for control in ['\t', '\r', '\u{1b}', '\0', '\u{7f}'] {
            let text = format!("a{control}b");
            let mut invalid = story();
            set(&mut invalid, text.clone());
            assert!(check(&invalid.to_string(), &evidence()).is_err());
            set(&mut encoded["story"], text);
            assert!(CheckedBundle::decode(&encoded.to_string()).is_err());
        }
        let text = format!("**{}**\n`x`", "x".repeat(593));
        let mut invalid = story();
        set(&mut invalid, text.clone());
        assert!(check(&invalid.to_string(), &evidence()).is_err());
        set(&mut encoded["story"], text);
        assert!(CheckedBundle::decode(&encoded.to_string()).is_err());
    }
}

#[test]
fn title_and_log_reject_line_feeds_and_title_counts_markers() {
    let mut valid = story();
    valid["setup"]["title"] = json!(format!("**{}**", "x".repeat(96)));
    let checked = check(&valid.to_string(), &evidence()).unwrap();
    assert!(CheckedBundle::decode(&checked.encode()).is_ok());
    for title in ["bad\ntitle".to_owned(), format!("**{}**", "x".repeat(97))] {
        valid["setup"]["title"] = json!(title);
        assert!(check(&valid.to_string(), &evidence()).is_err());
        let mut encoded: Value = serde_json::from_str(&checked.encode()).unwrap();
        encoded["story"]["setup"]["title"] = json!(title);
        assert!(CheckedBundle::decode(&encoded.to_string()).is_err());
    }
    let mut invalid = evidence();
    invalid.logs[0].name = "bad\nlog".into();
    assert!(check(&story().to_string(), &invalid).is_err());
    let mut encoded: Value = serde_json::from_str(&checked.encode()).unwrap();
    encoded["evidence"]["logs"][0]["name"] = json!("bad\nlog");
    assert!(CheckedBundle::decode(&encoded.to_string()).is_err());
}

#[test]
fn tour_summary_is_required_and_bounded_in_writer_and_wire(
) -> Result<(), Box<dyn std::error::Error>> {
    for (field, limit) in [("title", 100), ("description", 300)] {
        let mut raw = story();
        raw[field] = json!("ñ".repeat(limit));
        let checked = check(&raw.to_string(), &evidence())?;
        let wire: Value = serde_json::from_str(&checked.encode())?;
        assert_eq!(wire["story"][field], raw[field]);
        for bad in [
            None,
            Some("   ".into()),
            Some("x".repeat(limit + 1)),
            Some("two\nlines".into()),
            Some("a\tb".into()),
            Some("a\u{2028}b".into()),
            Some("a\u{2029}b".into()),
        ] {
            let mut candidate = raw.clone();
            let mut altered = wire.clone();
            for object in [&mut candidate, &mut altered["story"]] {
                if let Some(text) = &bad {
                    object[field] = json!(text);
                } else {
                    object.as_object_mut().ok_or("story")?.remove(field);
                }
            }
            assert!(
                check(&candidate.to_string(), &evidence()).is_err(),
                "{field} {bad:?}"
            );
            assert!(CheckedBundle::decode(&altered.to_string()).is_err());
        }
    }
    for text in [
        "**bold**",
        "A [link](path)",
        "Use \x60code\x60",
        "_emphasis_",
        "# Heading",
        "- Show `code`, **bold** and [a link](path)",
    ] {
        let mut raw = story();
        raw["description"] = json!(text);
        let bundle = check(&raw.to_string(), &evidence())?;
        let wire = CheckedBundle::decode(&bundle.encode())?;
        assert_eq!(
            serde_json::from_str::<Value>(&wire.encode())?["story"]["description"],
            text
        );
    }
    Ok(())
}

#[test]
fn tour_summary_queries_require_a_worker_or_nonempty_search_terms() {
    use command::{parse, TourCommand, USAGE};
    for form in ["list GUZ-2300", "search bill Paid", "search two more words"] {
        assert!(!matches!(parse(form), TourCommand::Usage(_)), "{form}");
    }
    for form in ["list --yes", "list w1 w2", "search   "] {
        assert_eq!(parse(form), TourCommand::Usage(None));
    }
    assert!(USAGE.contains("/tour search <words>") && USAGE.contains("/tour list"));
}
