//! Tests for main.rs functions.

use super::*;

#[test]
fn ralph_ask_is_an_unknown_subcommand() {
    let error = Cli::try_parse_from(["ralph", "ask", "hi"])
        .err()
        .map(|e| e.kind());
    assert_eq!(error, Some(clap::error::ErrorKind::InvalidSubcommand));
}

#[test]
fn the_cli_accepts_claude_as_a_verify_agent() {
    for agent in ["agy", "cursor", "codex", "claude", "opencode"] {
        assert!(Cli::try_parse_from(["ralph", "worker", "verify", agent]).is_ok());
    }
    for agent in ["tmux", "claude-headless", "claude-tmux"] {
        assert!(
            Cli::try_parse_from(["ralph", "worker", "verify", agent]).is_err(),
            "{agent}"
        );
    }
}

#[test]
fn the_hidden_drift_flags_come_as_a_pair_and_never_with_live() {
    let parse = |extra: &[&str]| {
        let mut args = vec!["ralph", "worker", "verify", "codex"];
        args.extend_from_slice(extra);
        Cli::try_parse_from(args).is_ok()
    };
    assert!(parse(&["--drift", "0.170.0", "--inbox", "/s/inbox"]));
    assert!(!parse(&["--drift", "0.170.0"]));
    assert!(!parse(&["--inbox", "/s/inbox"]));
    assert!(!parse(&[
        "--live", "--drift", "0.170.0", "--inbox", "/s/inbox"
    ]));
}

const CLI_REFERENCE: &str = include_str!("../../../docs/cli-reference.md");

#[test]
fn cli_reference_help_capture_matches_the_clap_long_help() {
    use clap::CommandFactory;
    let help = crate::cli::Cli::command().render_long_help().to_string();
    assert_eq!(
        ralph_core::docs_capture::block(CLI_REFERENCE, "ralph-help"),
        Some(help.trim_end())
    );
}

#[test]
fn cli_reference_has_a_ralph_mute_section() {
    let missing: Vec<&str> = [
        "## ralph mute",
        "| `mute` |",
        "mute store: <dir>",
        "mute: none",
    ]
    .into_iter()
    .filter(|fact| !CLI_REFERENCE.contains(fact))
    .collect();
    assert_eq!(missing, Vec::<&str>::new());
}

#[test]
fn cli_reference_has_a_ralph_serve_section() {
    let missing: Vec<&str> = [
        "## ralph serve",
        "| `serve` |",
        "guide/ralph-serve.md",
        "--print-socket",
        "ralph chat --connect",
    ]
    .into_iter()
    .filter(|fact| !CLI_REFERENCE.contains(fact))
    .collect();
    assert_eq!(missing, Vec::<&str>::new());
}

#[test]
fn serve_specs_drop_hidden_and_experimental_labels() {
    let context = include_str!("../../../docs/context/ralph-serve.md");
    let spec = include_str!("../../../docs/contributing/ralph-serve.md");
    for text in [context, spec] {
        assert!(!text.contains("(experimental, hidden)"), "{text}");
    }
    assert!(!spec.contains("It does not show in `ralph --help`"));
    assert!(!spec.contains(", hidden)"));
}
