use super::*;

#[test]
fn test_cli_chat_model_needs_a_thread_and_a_valid_value() {
    let Some(Commands::Chat(chat)) =
        Cli::try_parse_from(["ralph", "chat", "--thread", "auth", "--model", "haiku"])
            .unwrap()
            .command
    else {
        panic!("expected chat");
    };
    assert_eq!(chat.model.as_deref(), Some("haiku"));
    for args in [
        &["ralph", "chat", "--model", "haiku"][..],
        &["ralph", "chat", "--thread", "auth", "--model", "gpt-5"][..],
        &["ralph", "chat", "--thread", "auth", "--model"][..],
    ] {
        assert!(Cli::try_parse_from(args).is_err(), "{args:?}");
    }
    let err = Cli::try_parse_from(["ralph", "chat", "--model", "haiku"]).unwrap_err();
    assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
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
