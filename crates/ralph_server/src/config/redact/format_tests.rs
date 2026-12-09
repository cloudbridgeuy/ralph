use super::tests::{assert_secret, OPAQUE_BODY};
use super::*;
use serde_json::json;

const FORMAT_KEYS: [&str; 4] = [
    "opencode.model",
    "claude.model",
    "chat.claude.model",
    "chat.worker_base",
];

#[test]
fn documented_model_and_ref_values_stay_visible() {
    for (key, text) in [
        ("opencode.model", "openai/gpt-6.1-sol"),
        ("opencode.model", "gpt-5.1-codex-max"),
        ("claude.model", "opus[1m]"),
        ("claude.model", "sonnet[200k]"),
        ("claude.model", "claude-opus-4-1-20250805"),
        ("chat.claude.model", "opus[1m]"),
        ("chat.worker_base", "origin/main"),
        ("chat.worker_base", "release/1.2"),
        ("chat.worker_base", "main"),
        ("chat.worker_base", "feature/foo-bar"),
    ] {
        assert!(!redacts(key, &json!(text), false), "{key} {text}");
    }
    assert!(!redacts(
        "claude.model",
        &json!(["opus[1m]", "sonnet"]),
        false
    ));
}

#[test]
fn toml_datetimes_stay_visible_under_the_free_config_map() {
    for text in [
        "1979-05-27T07:32:00Z",
        "1979-05-27",
        "07:32:00",
        "1979-05-27 07:32:00.123456+01:00",
        "1979-05-27t07:32:00-08:00",
    ] {
        for value in [
            json!(text),
            json!({"a": {"b": text}}),
            json!([text, {"c": [text]}]),
        ] {
            assert!(
                !redacts("mermaid.style.config", &value, false),
                "{text} {value}"
            );
            assert!(
                !redacts("mermaid.style.config.flowchart.at", &value, false),
                "{text} {value}"
            );
        }
    }
}

#[test]
fn datetimes_are_hidden_outside_the_free_class() {
    for key in ["mermaid.style.palette", "mermaid.style.node"] {
        assert!(redacts(key, &json!("1979-05-27"), false), "{key}");
        assert!(redacts(key, &json!("07:32:00"), false), "{key}");
    }
    for key in FORMAT_KEYS {
        assert_secret(key, "1979-05-27 07:32:00");
        assert_secret(key, "1979-05-27T07:32:00+01:00x");
    }
}

#[test]
fn datetime_lookalikes_stay_hidden() {
    for text in [
        "2024-01-01T07:32:00Zsecret",
        "2024-1-1",
        "1979-05-27T07:32:00Z/x",
        "1979-05-27T07:32",
        "1979-05-27T07:32:00.Z",
        "1979-05-27T07:32:00.1234567890Z",
        "1979-05-27T07:32:00+0100",
        "1979-05-27  07:32:00",
        "07:32",
        "07:32:00Z",
    ] {
        assert!(
            redacts("mermaid.style.config.x", &json!(text), false),
            "{text}"
        );
    }
    assert!(redacts(
        "mermaid.style.config",
        &json!({"$__toml_private_datetime": "hunter2"}),
        false
    ));
}

fn format_fixtures() -> Vec<String> {
    vec![
        format!("{}{OPAQUE_BODY}", concat!("gh", "p_")),
        format!("{}{OPAQUE_BODY}", concat!("gh", "o_")),
        format!("{}{OPAQUE_BODY}", concat!("github", "_pat_")),
        format!("sk-ant-api03-{OPAQUE_BODY}"),
        concat!(
            "xo",
            "xb-123456789012-1234567890123-AbCdEf0123456789AbCdEf01"
        )
        .to_string(),
        concat!("AK", "IAIOSFODNN7EXAMPLE").to_string(),
        concat!("AS", "IAIOSFODNN7EXAMPLE").to_string(),
        concat!(
            "ey",
            "JhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abcdef"
        )
        .to_string(),
        "Bearer abc".to_string(),
        "-----BEGIN PRIVATE KEY-----".to_string(),
        "aGVsbG8gd29ybGQgc2VjcmV0MTI1".to_string(),
        "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b9f86d081884c7d659a2feaa0".to_string(),
        "123e4567-e89b-12d3-a456-426614174000".to_string(),
        "tok_AbCdEf0123456789xyzQ".to_string(),
        "myapp-AbCdEf0123456789".to_string(),
        "9f86d081-884c7d65-9a2feaa0-c55ad015-a3bf4f1b".to_string(),
        "/Users/alice/acme".to_string(),
        "~/x".to_string(),
        "~".to_string(),
        "a~b".to_string(),
        "../x".to_string(),
        "a/../b".to_string(),
        "origin/../etc".to_string(),
        "a//b".to_string(),
        "a/".to_string(),
        "/a".to_string(),
        r"C:\Users\alice".to_string(),
        r"\\host\share".to_string(),
        "%USERPROFILE%".to_string(),
        "$HOME".to_string(),
        "${HOME}".to_string(),
        "a@b".to_string(),
        "a:b@host".to_string(),
        "https://x".to_string(),
        "my password is hunter2".to_string(),
        "a b".to_string(),
        "a\"b".to_string(),
        "a!".to_string(),
        "#abc".to_string(),
        "x*y".to_string(),
        "a|b".to_string(),
        "a\u{200B}b".to_string(),
        "opus[1m]x".to_string(),
        "opus[ghp_x]".to_string(),
        "opus[1x]".to_string(),
        "opus[]".to_string(),
        "opus[1m".to_string(),
        "opus[1234k]".to_string(),
        "opus[1m][1m]".to_string(),
        "[1m]".to_string(),
        format!("openai/{}{OPAQUE_BODY}", concat!("gh", "p_")),
        "a/b/c/d".to_string(),
        "a..b".to_string(),
        "x".repeat(65),
    ]
}

#[test]
fn format_fields_hide_every_secret_and_path_shape() {
    for key in FORMAT_KEYS {
        for text in format_fixtures() {
            assert_secret(key, &text);
            assert!(redacts(key, &json!([text]), false), "{key} {text}");
        }
    }
}

#[test]
fn the_slash_model_allows_one_slash_and_the_alias_none() {
    assert!(!redacts("opencode.model", &json!("a/b"), false));
    assert_secret("opencode.model", "a/b/c");
    assert_secret("claude.model", "openai/gpt-6.1-sol");
    assert_secret("chat.claude.model", "a/b");
    assert!(!redacts("chat.worker_base", &json!("a/b/c"), false));
    assert_secret("opencode.model", "opus[1m]");
    assert_secret("chat.worker_base", "opus[1m]");
}

#[test]
fn other_model_keys_take_a_bare_model_id() {
    for key in ["agy.model", "codex.model", "nap.model"] {
        assert!(!redacts(key, &json!("gpt-5.1-codex-max"), false), "{key}");
        assert_secret(key, "a/b");
        assert_secret(key, "opus[1m]");
    }
}

#[test]
fn git_refs_reject_lock_and_trailing_dot_segments() {
    for text in ["a/b.lock", "a./b", "a/b."] {
        assert_secret("chat.worker_base", text);
    }
}

#[test]
fn git_refs_reject_colons() {
    for text in ["alice:hunter2", "host:2222/alice", "a:b"] {
        assert_secret("chat.worker_base", text);
    }
}

#[test]
fn out_of_range_datetimes_stay_hidden() {
    for text in [
        "9999-99-99",
        "2024-13-01",
        "2024-00-10",
        "2024-01-32",
        "2024-01-00",
        "24:00:00",
        "12:60:00",
        "12:00:61",
        "1979-05-27T07:32:00+24:00",
        "1979-05-27T07:32:00-24:00",
        "1979-05-27T07:32:00+25:00",
        "1979-05-27T07:32:00+01:60",
    ] {
        assert!(
            redacts("mermaid.style.config.x", &json!(text), false),
            "{text}"
        );
    }
}

#[test]
fn real_datetimes_in_range_stay_visible() {
    for text in [
        "1979-05-27T07:32:00Z",
        "1979-05-27",
        "07:32:00",
        "1979-05-27 07:32:00.999999+01:00",
        "2016-12-31T23:59:60Z",
        "2024-12-31T23:59:59-23:59",
        "4111-11-11T11:11:11.111111111+11:11",
    ] {
        assert!(
            !redacts("mermaid.style.config.x", &json!(text), false),
            "{text}"
        );
    }
}

#[test]
fn the_total_cap_is_64_characters_for_every_format_field() {
    let word = "ghijklmnopqrstuvwxyzghij";
    let over = format!("{word}-{word}-{word}");
    let exact = format!("{word}-{word}-ghijklmnopqrst");
    assert_eq!(over.len(), 74);
    assert_eq!(exact.len(), 64);
    for key in ["opencode.model", "claude.model", "chat.worker_base"] {
        assert_secret(key, &over);
        assert!(!redacts(key, &json!(exact), false), "{key}");
    }
}

#[test]
fn size_suffix_digits_must_be_ascii_digits() {
    for text in ["opus[abm]", "opus[a/bm]", "opus[x9m]", "opus[\u{663}m]"] {
        assert_secret("claude.model", text);
        assert_secret("chat.claude.model", text);
    }
}

#[test]
fn non_ascii_and_over_long_datetimes_stay_hidden() {
    for text in [
        "1979-05-27T07:32:00.123456789+01:00x",
        "１979-05-27",
        "1979-05-27T07:32:00é",
        "1979-05-27T07:32:00.123456789+01:00 extra",
    ] {
        assert!(
            redacts("mermaid.style.config.x", &json!(text), false),
            "{text}"
        );
    }
}

const MODEL_KEYS: [&str; 10] = [
    "claude.model",
    "chat.claude.model",
    "opencode.model",
    "nap.model",
    "agy.model",
    "chat.agy.model",
    "codex.model",
    "cursor.model",
    "schedule.model",
    "tag.model",
];

fn shown<'a>(key: &str, texts: &[&'a str]) -> Vec<&'a str> {
    texts
        .iter()
        .copied()
        .filter(|text| !redacts(key, &json!([text]), false))
        .collect()
}

fn assert_all_hidden(keys: &[&str], texts: &[&str]) {
    let leaked: Vec<String> = keys
        .iter()
        .flat_map(|key| {
            shown(key, texts)
                .into_iter()
                .map(move |text| format!("{key} {text}"))
        })
        .collect();
    assert!(leaked.is_empty(), "shown: {leaked:?}");
}

#[test]
fn diff_args_hide_flags_that_are_not_on_the_allow_list() {
    assert_all_hidden(
        &["changes.diff_args"],
        &["--hunter-two", "--no-hunter", "-wb", "--opus", "-Q"],
    );
}

#[test]
fn diff_args_hide_bare_words_and_pathspecs() {
    assert_all_hidden(
        &["changes.diff_args"],
        &["monkey", "secrets", "src.rs", "HEAD"],
    );
}

#[test]
fn diff_args_hide_listed_flags_with_unlisted_values() {
    assert_all_hidden(
        &["changes.diff_args"],
        &[
            "--color=hunter2",
            "--word-diff=hunter",
            "--diff-algorithm=alice",
            "--relative=src",
            "--word-diff-regex=x",
            "--stat=abc",
        ],
    );
}

#[test]
fn diff_args_hide_counts_longer_than_four_digits() {
    assert_all_hidden(
        &["changes.diff_args"],
        &["-U12345", "--unified=12345", "--stat=12345"],
    );
}

#[test]
fn diff_args_show_known_flags_and_their_listed_values() {
    let flags = [
        "--stat",
        "-U3",
        "--color=always",
        "--diff-algorithm=patience",
        "--word-diff=color",
        "--unified=3",
        "--",
        "--name-only",
        "-w",
        "--no-color",
    ];
    assert!(!redacts("changes.diff_args", &json!(flags), false));
}

#[test]
fn a_model_with_a_word_after_the_colon_is_hidden() {
    assert_all_hidden(
        &MODEL_KEYS[..3],
        &["alice:hunter2", "a:b:c", "x:", "gpt:abc"],
    );
}

#[test]
fn every_other_model_key_hides_a_word_after_the_colon() {
    assert_all_hidden(&MODEL_KEYS[3..], &["alice:hunter2"]);
}

#[test]
fn a_model_colon_tag_may_be_a_short_version_size_or_latest() {
    let ids = [
        "x:1",
        "qwen2.5:7b",
        "qwen2.5:0.5b",
        "llama3:latest",
        "anthropic.claude-3-5-sonnet-20240620-v1:0",
        "gpt-5.1-codex-max",
    ];
    for key in MODEL_KEYS {
        assert!(shown(key, &ids).len() == ids.len(), "{key}");
    }
    assert!(!redacts(
        "opencode.model",
        &json!("ollama/qwen2.5:7b"),
        false
    ));
}
