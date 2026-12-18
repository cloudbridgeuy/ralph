use super::*;

#[test]
fn test_cli_chat_model_accepts_claude_and_gemini_on_main_and_thread() {
    for (argv, expected) in [
        (
            &["ralph", "chat", "--thread", "auth", "--model", "haiku"][..],
            "haiku",
        ),
        (
            &["ralph", "chat", "--model", "gemini-4-neon-high"][..],
            "gemini-4-neon-high",
        ),
        (
            &[
                "ralph",
                "chat",
                "--thread",
                "auth",
                "--model",
                "gemini-4-neon-high",
            ][..],
            "gemini-4-neon-high",
        ),
        (&["ralph", "chat", "--model", "gpt-5"][..], "gpt-5"),
        (
            &["ralph", "chat", "--thread", "auth", "--model", "gpt-5"][..],
            "gpt-5",
        ),
    ] {
        let Some(Commands::Chat(chat)) = Cli::try_parse_from(argv).unwrap().command else {
            panic!("expected chat");
        };
        assert_eq!(
            chat.model.as_ref().map(|model| model.as_str()),
            Some(expected)
        );
    }
    for args in [
        &["ralph", "chat", "--thread", "auth", "--model"][..],
        &["ralph", "chat", "--model="][..],
        &["ralph", "chat", "--model", "bad model"][..],
        &["ralph", "chat", "--model", "bad\u{1b}model"][..],
        &["ralph", "chat", "--model=-bad"][..],
    ] {
        assert!(Cli::try_parse_from(args).is_err(), "{args:?}");
    }
}

#[test]
fn test_cli_chat_effort_parses_fx_effort_tokens() {
    for (argv, expected) in [
        (&["ralph", "chat", "--effort", "high"][..], "high"),
        (
            &["ralph", "chat", "--thread", "auth", "--effort", "extra"][..],
            "extra",
        ),
    ] {
        let Some(Commands::Chat(chat)) = Cli::try_parse_from(argv).unwrap().command else {
            panic!("expected chat");
        };
        assert_eq!(
            chat.effort.as_ref().map(|effort| effort.as_str()),
            Some(expected)
        );
    }
    for args in [
        &["ralph", "chat", "--effort"][..],
        &["ralph", "chat", "--effort="][..],
        &["ralph", "chat", "--effort", "two words"][..],
        &["ralph", "chat", "--effort", "bad\u{1b}effort"][..],
        &["ralph", "chat", "--effort=-bad"][..],
    ] {
        assert!(Cli::try_parse_from(args).is_err(), "{args:?}");
    }
}

#[test]
fn test_cli_chat_connect_excludes_thread_and_store() {
    let ok = Cli::try_parse_from(["ralph", "chat", "--connect", "/tmp/s.sock"]);
    assert!(ok.is_ok());
    for flag in [["--thread", "auth"], ["--store", "/tmp/x"]] {
        let args = [
            "ralph",
            "chat",
            "--connect",
            "/tmp/s.sock",
            flag[0],
            flag[1],
        ];
        assert!(Cli::try_parse_from(args).is_err(), "{flag:?}");
    }
}

fn connect_error(flags: &[&str]) -> Option<String> {
    let args = ["ralph", "chat", "--connect", "/tmp/s.sock"];
    Cli::try_parse_from(args.iter().chain(flags))
        .err()
        .map(|error| error.to_string())
}

#[test]
fn a_chat_flag_that_connect_ignores_is_a_usage_error() {
    for flags in [
        &["--name", "x"][..],
        &["--new"],
        &["--model", "haiku"],
        &["--effort", "high"],
        &["--recent-history-tokens", "9"],
        &["--skill", "/tmp/x"],
        &["--permission-mode", "plan"],
        &["--worktree-dir", "/tmp/x"],
    ] {
        let error = connect_error(flags).unwrap_or_default();
        assert!(
            error.contains(&format!("'{}", flags[0])),
            "{flags:?}: {error}"
        );
        assert!(error.contains("cannot be used with"), "{flags:?}: {error}");
    }
}

#[test]
fn a_chat_flag_that_connect_honours_is_accepted() {
    for flags in [
        &["--wrap-width", "80"][..],
        &["--no-inbox-sound", "--no-inbox-notification"],
        &["--skip-summary"],
    ] {
        assert_eq!(connect_error(flags), None, "{flags:?}");
    }
}

#[test]
fn a_prompt_pane_needs_connect_and_a_pair_needs_a_prompt_pane() {
    let pane = Cli::try_parse_from(["ralph", "chat", "--connect", "/tmp/s.sock", "--prompt"]);
    let Ok(Some(Commands::Chat(args))) = pane.map(|cli| cli.command) else {
        panic!("a prompt pane must parse");
    };
    assert!(args.prompt);
    assert_eq!(args.pair, None);
    assert_eq!(connect_error(&["--prompt", "--pair", "calm-otter"]), None);
    for (argv, needs) in [
        (&["ralph", "chat", "--prompt"][..], "--connect"),
        (
            &["ralph", "chat", "--connect", "/tmp/s.sock", "--pair", "a"],
            "--prompt",
        ),
    ] {
        let error = Cli::try_parse_from(argv)
            .map(|_| ())
            .unwrap_err()
            .to_string();
        assert!(error.contains(needs), "{argv:?}: {error}");
    }
    let bad = connect_error(&["--prompt", "--pair", "Calm Otter"]).unwrap_or_default();
    assert!(
        bad.contains("lowercase letters, digits and dashes"),
        "{bad}"
    );
}
