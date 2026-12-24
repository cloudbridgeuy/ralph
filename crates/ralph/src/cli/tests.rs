//! Tests for CLI argument parsing.

#[path = "tests/chat_model.rs"]
mod chat_model;

use super::*;

#[test]
fn test_cli_bare_ralph_has_no_subcommand() {
    let cli = Cli::try_parse_from(["ralph"]).unwrap();
    assert!(cli.command.is_none());
}

#[test]
fn test_cli_version_flags_render_the_current_version() {
    for flag in ["--version", "-V"] {
        let err = Cli::try_parse_from(["ralph", flag]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayVersion);
        assert!(err.to_string().contains(crate::version::current()));
    }
}

#[test]
fn worker_mcp_reads_the_wake_up_flag_from_the_claude_server_entry() {
    let server = ralph_core::worker::acp_mcp_server(
        std::path::Path::new("ralph"),
        "A",
        std::path::Path::new("/s/inbox"),
        std::path::Path::new("/s/claude/A"),
        None,
    );
    let args = server["args"].as_array().unwrap().iter();
    let args = std::iter::once("ralph").chain(args.map(|arg| arg.as_str().unwrap()));
    let Some(Commands::WorkerMcp(args)) = Cli::try_parse_from(args).unwrap().command else {
        panic!("expected worker-mcp");
    };
    assert!(args.wakes_after_turn);
}

#[test]
fn test_cli_chat_tag_takes_store_run_and_timeout() {
    let Some(Commands::ChatTag(tag)) = Cli::try_parse_from([
        "ralph",
        "chat-tag",
        "--store",
        "X",
        "--run",
        "R",
        "--timeout",
        "9",
    ])
    .unwrap()
    .command
    else {
        panic!("expected chat-tag");
    };
    assert_eq!(tag.store, std::path::PathBuf::from("X"));
    assert_eq!(tag.run.as_deref(), Some("R"));
    assert_eq!(tag.timeout, 9);
}

#[test]
fn test_cli_serve_is_visible_and_documented() {
    use clap::CommandFactory;
    let Some(Commands::Serve(serve)) = Cli::try_parse_from(["ralph", "serve", "--store", "/x"])
        .unwrap()
        .command
    else {
        panic!("expected serve");
    };
    assert_eq!(serve.store, Some(std::path::PathBuf::from("/x")));
    let Some(Commands::Serve(default_serve)) =
        Cli::try_parse_from(["ralph", "serve"]).unwrap().command
    else {
        panic!("expected serve");
    };
    assert_eq!(default_serve.store, None);
    let mut cmd = Cli::command();
    let serve_cmd = cmd.find_subcommand_mut("serve").unwrap();
    assert!(!serve_cmd.is_hide_set());
    let help = serve_cmd.render_long_help().to_string();
    for want in ["foreground", "--store", "serve.sock", "--print-socket"] {
        assert!(help.contains(want), "missing {want:?} in:\n{help}");
    }
}

#[test]
fn test_cli_chat_connect_is_visible_and_documented() {
    use clap::CommandFactory;
    let Some(Commands::Chat(chat)) =
        Cli::try_parse_from(["ralph", "chat", "--connect", "/run/serve.sock"])
            .unwrap()
            .command
    else {
        panic!("expected chat");
    };
    assert_eq!(
        chat.connect,
        Some(ralph_core::serve_access::ConnectTarget::Socket(
            "/run/serve.sock".into()
        ))
    );
    assert!(Cli::try_parse_from([
        "ralph",
        "chat",
        "--connect",
        "/run/serve.sock",
        "--store",
        "/x"
    ])
    .is_err());
    let mut cmd = Cli::command();
    let chat_cmd = cmd.find_subcommand_mut("chat").unwrap();
    let connect = chat_cmd
        .get_arguments()
        .find(|arg| arg.get_id().as_str() == "connect")
        .unwrap();
    assert!(!connect.is_hide_set());
    let help = chat_cmd.render_long_help().to_string();
    assert!(help.contains("--connect <SOCK|URL>"), "{help}");
    assert!(help.contains("ralph://HOST:PORT/?token="), "{help}");
}

#[test]
fn test_cli_serve_parses_print_socket() {
    let Some(Commands::Serve(bare)) = Cli::try_parse_from(["ralph", "serve", "--store", "/x"])
        .unwrap()
        .command
    else {
        panic!("expected serve");
    };
    assert!(!bare.print_socket);
    let Some(Commands::Serve(printed)) =
        Cli::try_parse_from(["ralph", "serve", "--store", "/x", "--print-socket"])
            .unwrap()
            .command
    else {
        panic!("expected serve");
    };
    assert!(printed.print_socket);
}

#[test]
fn test_cli_chat_tag_is_hidden() {
    use clap::CommandFactory;
    let cli = Cli::command();
    let tag = cli.find_subcommand("chat-tag").unwrap();
    assert!(tag.is_hide_set());
}

#[test]
fn test_cli_chat_nap_takes_store_and_run() {
    let Some(Commands::ChatNap(nap)) =
        Cli::try_parse_from(["ralph", "chat-nap", "--store", "X", "--run", "R"])
            .unwrap()
            .command
    else {
        panic!("expected chat-nap");
    };
    assert_eq!(nap.store, std::path::PathBuf::from("X"));
    assert_eq!(nap.run.as_deref(), Some("R"));
}

#[test]
fn test_cli_chat_takes_recent_history_tokens() {
    let Some(Commands::Chat(chat)) =
        Cli::try_parse_from(["ralph", "chat", "--recent-history-tokens", "0"])
            .unwrap()
            .command
    else {
        panic!("expected chat");
    };
    assert_eq!(chat.recent_history_tokens, Some(0));
}

#[test]
fn test_cli_chat_takes_a_wrap_width() {
    let Some(Commands::Chat(chat)) = Cli::try_parse_from(["ralph", "chat", "--wrap-width", "80"])
        .unwrap()
        .command
    else {
        panic!("expected chat");
    };
    assert_eq!(chat.wrap_width, Some(80));
}

#[test]
fn test_cli_chat_takes_a_name() {
    let Some(Commands::Chat(chat)) = Cli::try_parse_from(["ralph", "chat", "--name", "review"])
        .unwrap()
        .command
    else {
        panic!("expected chat");
    };
    assert_eq!(chat.name.as_deref(), Some("review"));
    let Some(Commands::Chat(chat)) = Cli::try_parse_from(["ralph", "chat"]).unwrap().command else {
        panic!("expected chat");
    };
    assert_eq!(chat.name, None);
}

#[test]
fn test_cli_chat_history_rejects_a_name() {
    let err = Cli::try_parse_from(["ralph", "chat", "history", "zoom", "4-7", "--name", "x"])
        .unwrap_err();
    assert_eq!(err.kind(), clap::error::ErrorKind::UnknownArgument);
}

#[test]
fn test_cli_chat_name_flag_still_parses_for_a_bare_chat() {
    let Some(Commands::Chat(chat)) = Cli::try_parse_from(["ralph", "chat", "--name", "x"])
        .unwrap()
        .command
    else {
        panic!("expected chat");
    };
    assert_eq!(chat.name.as_deref(), Some("x"));
}

#[test]
fn test_cli_chat_takes_a_worktree_dir_and_chat_mcp_a_socket() {
    let Some(Commands::Chat(chat)) =
        Cli::try_parse_from(["ralph", "chat", "--worktree-dir", "~/wt"])
            .unwrap()
            .command
    else {
        panic!("expected chat");
    };
    assert_eq!(chat.worktree_dir.as_deref(), Some("~/wt"));
    let Some(Commands::ChatMcp(mcp)) = Cli::try_parse_from([
        "ralph",
        "chat-mcp",
        "--store",
        "/s",
        "--socket",
        "/s/chat-1.sock",
    ])
    .unwrap()
    .command
    else {
        panic!("expected chat-mcp");
    };
    assert_eq!(mcp.socket, std::path::PathBuf::from("/s/chat-1.sock"));
}

#[test]
fn test_cli_rejects_removed_session_commands() {
    for args in [
        ["ralph", "replay", "quiet-mountain"],
        ["ralph", "sessions", "--all"],
    ] {
        assert!(Cli::try_parse_from(args).is_err(), "{args:?}");
    }
}

#[test]
fn test_cli_wire_defaults_and_flags() {
    let Some(Commands::Wire(wire)) = Cli::try_parse_from(["ralph", "wire"]).unwrap().command else {
        panic!("expected wire");
    };
    assert_eq!(wire.provider, WireProvider::Anthropic);
    assert_eq!(wire.port, 0);
    assert!(wire.upstream.is_none() && wire.dir.is_none() && !wire.responses);

    let Some(Commands::Wire(wire)) = Cli::try_parse_from([
        "ralph",
        "wire",
        "--port",
        "9",
        "--upstream",
        "http://u",
        "--dir",
        "/d",
        "--responses",
    ])
    .unwrap()
    .command
    else {
        panic!("expected wire");
    };
    assert_eq!(wire.port, 9);
    assert_eq!(wire.upstream.as_deref(), Some("http://u"));
    assert!(wire.responses);
}

#[test]
fn the_cli_refuses_worker_stop_hook() {
    let args = [
        "ralph",
        "worker-stop-hook",
        "--reported",
        "R",
        "--unreported",
        "U",
    ];
    assert!(Cli::try_parse_from(args).is_err());
}

#[test]
fn test_cli_chat_history_takes_a_scope() {
    let Some(Commands::Chat(chat)) = Cli::try_parse_from([
        "ralph", "chat", "--thread", "t1", "history", "recall", "x", "--in", "main",
    ])
    .unwrap()
    .command
    else {
        panic!("expected chat");
    };
    let Some(ChatCommand::History(history)) = chat.command else {
        panic!("expected chat history");
    };
    assert_eq!(history.scope.as_deref(), Some("main"));
}

#[test]
fn test_cli_chat_history_takes_a_tool_words_cursor_and_store() {
    let Some(Commands::Chat(chat)) = Cli::try_parse_from([
        "ralph", "chat", "history", "search", "rate", "limit", "--cursor", "c1", "--store", "/s",
    ])
    .unwrap()
    .command
    else {
        panic!("expected chat");
    };
    assert_eq!(chat.store, Some(std::path::PathBuf::from("/s")));
    let Some(ChatCommand::History(history)) = chat.command else {
        panic!("expected chat history");
    };
    assert_eq!(history.tool, Some(HistoryTool::Search));
    assert_eq!(history.words, ["rate", "limit"]);
    assert_eq!(history.cursor.as_deref(), Some("c1"));
    assert_eq!(history.scope, None);
    let Some(Commands::Chat(chat)) =
        Cli::try_parse_from(["ralph", "chat", "--store", "/s", "history", "zoom", "4-7"])
            .unwrap()
            .command
    else {
        panic!("expected chat");
    };
    assert_eq!(chat.store, Some(std::path::PathBuf::from("/s")));
    assert!(Cli::try_parse_from(["ralph", "chat", "history", "zoom"]).is_err());
    assert!(Cli::try_parse_from(["ralph", "chat", "history", "drop", "1"]).is_err());
}

#[test]
fn test_cli_upgrade_takes_check_and_force() {
    let Some(Commands::Upgrade(upgrade)) =
        Cli::try_parse_from(["ralph", "upgrade", "--check", "--force"])
            .unwrap()
            .command
    else {
        panic!("expected upgrade");
    };
    assert!(upgrade.check && upgrade.force);
}

#[test]
fn test_cli_chat_thread_takes_a_short_lowercase_name() {
    let Some(Commands::Chat(chat)) = Cli::try_parse_from(["ralph", "chat", "--thread", "auth"])
        .unwrap()
        .command
    else {
        panic!("expected chat");
    };
    assert_eq!(chat.thread.map(|t| t.to_string()).as_deref(), Some("auth"));
    assert!(Cli::try_parse_from(["ralph", "chat", "--thread", "Auth fix", "--new"]).is_ok());
    for bad in ["", "main", "a\x1bb", &"a".repeat(81)] {
        assert!(
            Cli::try_parse_from(["ralph", "chat", "--thread", bad]).is_err(),
            "{bad}"
        );
    }
    let Some(Commands::Chat(chat)) = Cli::try_parse_from([
        "ralph", "chat", "history", "zoom", "auth:0", "--thread", "auth",
    ])
    .unwrap()
    .command
    else {
        panic!("expected chat");
    };
    assert!(chat.thread.is_some());
}

#[test]
fn test_cli_thread_ls_and_drop_take_a_store() {
    let Some(Commands::Thread(thread)) = Cli::try_parse_from(["ralph", "thread", "ls"])
        .unwrap()
        .command
    else {
        panic!("expected thread");
    };
    assert!(matches!(
        thread.command,
        ThreadCommand::Ls { merged: false }
    ));
    let Some(Commands::Thread(thread)) = Cli::try_parse_from(["ralph", "thread", "ls", "--merged"])
        .unwrap()
        .command
    else {
        panic!("expected thread");
    };
    assert!(matches!(thread.command, ThreadCommand::Ls { merged: true }));
    let Some(Commands::Thread(thread)) =
        Cli::try_parse_from(["ralph", "thread", "drop", "auth", "--store", "/s"])
            .unwrap()
            .command
    else {
        panic!("expected thread");
    };
    assert_eq!(thread.store, Some(std::path::PathBuf::from("/s")));
    let ThreadCommand::Drop { name } = thread.command else {
        panic!("expected drop");
    };
    assert_eq!(name.to_string(), "auth");
    assert!(Cli::try_parse_from(["ralph", "thread", "drop", "main"]).is_err());
}

#[test]
fn test_cli_thread_park_and_revive_take_a_name() {
    for (verb, park) in [("park", true), ("revive", false)] {
        let Some(Commands::Thread(thread)) = Cli::try_parse_from(["ralph", "thread", verb, "auth"])
            .unwrap()
            .command
        else {
            panic!("expected thread");
        };
        let name = match (thread.command, park) {
            (ThreadCommand::Park { name }, true) | (ThreadCommand::Revive { name }, false) => name,
            (other, _) => panic!("{verb} parsed as {other:?}"),
        };
        assert_eq!(name.to_string(), "auth");
        assert!(Cli::try_parse_from(["ralph", "thread", verb, "main"]).is_err());
    }
}

#[test]
fn test_cli_thread_merge_takes_view() {
    for (args, view) in [
        (&["ralph", "thread", "merge", "auth"][..], false),
        (&["ralph", "thread", "merge", "auth", "--rebase"][..], true),
        (&["ralph", "thread", "merge", "auth", "--view"][..], true),
    ] {
        let Some(Commands::Thread(thread)) = Cli::try_parse_from(args).unwrap().command else {
            panic!("expected thread");
        };
        let ThreadCommand::Merge { name, view: got } = thread.command else {
            panic!("expected merge");
        };
        assert_eq!(
            (name.to_string(), got),
            ("auth".to_string(), view),
            "{args:?}"
        );
    }
}

#[test]
fn test_cli_thread_merge_refuses_a_repeated_view_flag_or_its_alias() {
    for flags in [["--view", "--rebase"], ["--view", "--view"]] {
        let args = ["ralph", "thread", "merge", "auth", flags[0], flags[1]];
        assert!(Cli::try_parse_from(args).is_err(), "{flags:?}");
    }
}

#[test]
fn test_cli_thread_merge_help_hides_the_rebase_alias() {
    use clap::CommandFactory;
    let mut command = Cli::command();
    let merge = command
        .find_subcommand_mut("thread")
        .and_then(|thread| thread.find_subcommand_mut("merge"))
        .unwrap();
    let help = merge.render_long_help().to_string();
    assert!(help.contains("--view"), "{help}");
    assert!(!help.contains("rebase"), "{help}");
}

#[test]
fn test_cli_thread_pull_takes_a_name() {
    let Some(Commands::Thread(thread)) = Cli::try_parse_from(["ralph", "thread", "pull", "auth"])
        .unwrap()
        .command
    else {
        panic!("expected thread");
    };
    let ThreadCommand::Pull { name } = thread.command else {
        panic!("expected pull");
    };
    assert_eq!(name.to_string(), "auth");
    assert!(Cli::try_parse_from(["ralph", "thread", "pull", "main"]).is_err());
}

#[test]
fn cli_parses_thread_watch_with_store_or_connect_but_not_both() {
    let Some(Commands::Thread(thread)) = Cli::try_parse_from(["ralph", "thread", "watch"])
        .unwrap()
        .command
    else {
        panic!("expected thread");
    };
    assert!(matches!(
        thread.command,
        ThreadCommand::Watch { connect: None }
    ));
    assert_eq!(thread.store, None);

    let Some(Commands::Thread(thread)) =
        Cli::try_parse_from(["ralph", "thread", "watch", "--store", "/s"])
            .unwrap()
            .command
    else {
        panic!("expected thread");
    };
    assert!(matches!(
        thread.command,
        ThreadCommand::Watch { connect: None }
    ));
    assert_eq!(thread.store, Some(std::path::PathBuf::from("/s")));

    let Some(Commands::Thread(thread)) =
        Cli::try_parse_from(["ralph", "thread", "watch", "--connect", "/tmp/serve.sock"])
            .unwrap()
            .command
    else {
        panic!("expected thread");
    };
    let ThreadCommand::Watch {
        connect: Some(target),
    } = thread.command
    else {
        panic!("expected watch with connect");
    };
    assert_eq!(target.to_string(), "/tmp/serve.sock");

    assert!(Cli::try_parse_from([
        "ralph",
        "thread",
        "watch",
        "--store",
        "/s",
        "--connect",
        "/tmp/serve.sock",
    ])
    .is_err());
}

#[test]
fn test_cli_inbox_post_takes_store_from_and_input() {
    let Some(Commands::Inbox(inbox)) = Cli::try_parse_from([
        "ralph",
        "inbox",
        "post",
        "--store",
        "S",
        "--from",
        "ci",
        "report.txt",
    ])
    .unwrap()
    .command
    else {
        panic!("expected inbox");
    };
    let InboxCommand::Post { store, from, input } = inbox.command;
    assert_eq!(store, PathBuf::from("S"));
    assert_eq!(from, "ci");
    assert_eq!(input, PathBuf::from("report.txt"));
}

#[test]
fn test_cli_inbox_post_takes_dash_for_stdin() {
    let Some(Commands::Inbox(inbox)) = Cli::try_parse_from([
        "ralph", "inbox", "post", "--store", "S", "--from", "ci", "-",
    ])
    .unwrap()
    .command
    else {
        panic!("expected inbox");
    };
    let InboxCommand::Post { input, .. } = inbox.command;
    assert_eq!(input, PathBuf::from("-"));
}

#[test]
fn test_cli_inbox_post_requires_store_from_and_input() {
    for args in [
        vec!["ralph", "inbox", "post", "--from", "ci", "-"],
        vec!["ralph", "inbox", "post", "--store", "S", "-"],
        vec!["ralph", "inbox", "post", "--store", "S", "--from", "ci"],
    ] {
        assert!(Cli::try_parse_from(&args).is_err(), "{args:?}");
    }
}

#[test]
fn test_cli_inbox_post_rejects_a_bad_source() {
    for bad in ["external:x", "Ci", "-x", "", &"a".repeat(33)] {
        assert!(
            Cli::try_parse_from(["ralph", "inbox", "post", "--store", "S", "--from", bad, "-"])
                .is_err(),
            "{bad}"
        );
    }
}

fn subcommand(path: &[&str]) -> clap::Command {
    use clap::CommandFactory;
    path.iter().fold(Cli::command(), |command, name| {
        command
            .find_subcommand(name)
            .unwrap_or_else(|| panic!("no subcommand {name}"))
            .clone()
    })
}

fn long_about(command: &clap::Command) -> String {
    command
        .get_long_about()
        .or(command.get_about())
        .map(ToString::to_string)
        .unwrap_or_default()
}

#[test]
fn test_cli_top_level_help_names_every_worker_agent() {
    let text = long_about(&subcommand(&[]));
    for agent in ["claude", "cursor", "codex", "opencode"] {
        assert!(text.contains(agent), "{agent} missing from: {text}");
    }
}

#[test]
fn test_cli_thread_about_names_every_subcommand() {
    let about = subcommand(&["thread"])
        .get_about()
        .map(ToString::to_string)
        .unwrap_or_default();
    for name in ["ls", "drop", "merge", "park", "revive", "pull"] {
        assert!(about.contains(name), "{name} missing from: {about}");
    }
}

#[test]
fn test_cli_chat_inbox_and_thread_arguments_have_help() {
    let paths: [&[&str]; 10] = [
        &["chat"],
        &["chat", "history"],
        &["inbox", "post"],
        &["serve"],
        &["thread"],
        &["thread", "drop"],
        &["thread", "merge"],
        &["thread", "park"],
        &["thread", "revive"],
        &["thread", "pull"],
    ];
    let mut missing = Vec::new();
    for path in paths {
        let mut command = subcommand(path);
        command.build();
        for arg in command.get_arguments() {
            let id = arg.get_id().as_str();
            if matches!(id, "help" | "version") {
                continue;
            }
            let help = arg.get_help().or(arg.get_long_help());
            if help.is_none_or(|text| text.to_string().trim().is_empty()) {
                missing.push(format!("{} {id}", path.join(" ")));
            }
        }
    }
    assert!(missing.is_empty(), "no help: {missing:?}");
}

#[test]
fn parses_licenses_subcommand() {
    let parsed = Cli::try_parse_from(["ralph", "licenses"])
        .ok()
        .and_then(|cli| cli.command);
    assert!(matches!(parsed, Some(Commands::Licenses)));
}

#[test]
fn test_cli_hook_bridge_takes_the_socket_in_argv() {
    let cli =
        Cli::try_parse_from(["ralph", "hook-bridge", "--socket", "/run/w1/hook.sock"]).unwrap();
    let Some(Commands::HookBridge(args)) = cli.command else {
        panic!("not hook-bridge");
    };
    assert_eq!(args.socket, std::path::PathBuf::from("/run/w1/hook.sock"));
    assert!(Cli::try_parse_from(["ralph", "hook-bridge"]).is_err());
}

#[test]
fn test_cli_chat_history_search_takes_a_tag() {
    let cli = Cli::try_parse_from([
        "ralph", "chat", "history", "search", "ship", "--tag", "rule",
    ])
    .unwrap();
    let Some(Commands::Chat(chat)) = cli.command else {
        panic!("expected chat");
    };
    let Some(ChatCommand::History(history)) = chat.command else {
        panic!("expected chat history");
    };
    assert_eq!(history.tag.as_deref(), Some("rule"));
}

fn parse_history(args: &[&str]) -> Result<HistoryArgs, clap::Error> {
    let mut argv = vec!["ralph", "chat", "history"];
    argv.extend_from_slice(args);
    let cli = Cli::try_parse_from(argv)?;
    let Some(Commands::Chat(chat)) = cli.command else {
        panic!("expected chat");
    };
    let Some(ChatCommand::History(history)) = chat.command else {
        panic!("expected chat history");
    };
    Ok(history)
}

#[test]
fn test_cli_chat_history_search_tag_alone_has_no_words() {
    let history = parse_history(&["search", "--tag", "rule"]).unwrap();
    assert!(history.words.is_empty());
    assert_eq!(history.tag.as_deref(), Some("rule"));
}

#[test]
fn test_cli_chat_history_search_with_words_and_tag_keeps_both() {
    let history = parse_history(&["search", "ship", "--tag", "rule"]).unwrap();
    assert_eq!(history.words, vec!["ship".to_string()]);
    assert_eq!(history.tag.as_deref(), Some("rule"));
}

#[test]
fn test_cli_chat_history_search_without_tag_or_words_fails() {
    assert!(parse_history(&["search"]).is_err());
}

#[test]
fn test_cli_chat_history_read_without_words_fails() {
    assert!(parse_history(&["read"]).is_err());
}

#[test]
fn test_cli_chat_history_stats_parses() {
    let Some(Commands::Chat(chat)) = Cli::try_parse_from(["ralph", "chat", "history", "stats"])
        .unwrap()
        .command
    else {
        panic!("expected chat");
    };
    let Some(ChatCommand::History(history)) = chat.command else {
        panic!("expected chat history");
    };
    let Some(HistorySub::Stats(stats)) = history.stats else {
        panic!("expected stats");
    };
    assert_eq!((stats.gap, stats.few_hits), (120, 2));
    assert_eq!(history.tool, None);
}

#[test]
fn test_cli_chat_history_stats_takes_gap_and_few_hits() {
    let Some(Commands::Chat(chat)) = Cli::try_parse_from([
        "ralph",
        "chat",
        "history",
        "stats",
        "--gap",
        "30",
        "--few-hits",
        "5",
    ])
    .unwrap()
    .command
    else {
        panic!("expected chat");
    };
    let Some(ChatCommand::History(history)) = chat.command else {
        panic!("expected chat history");
    };
    let Some(HistorySub::Stats(stats)) = history.stats else {
        panic!("expected stats");
    };
    assert_eq!((stats.gap, stats.few_hits), (30, 5));
}

#[test]
fn parses_history_decay() {
    let history_of = |args: &[&str]| {
        let Some(Commands::Chat(chat)) = Cli::try_parse_from(args).unwrap().command else {
            panic!("expected chat");
        };
        let Some(ChatCommand::History(history)) = chat.command else {
            panic!("expected chat history");
        };
        history
    };
    let Some(HistorySub::Decay(decay)) = history_of(&["ralph", "chat", "history", "decay"]).stats
    else {
        panic!("expected decay");
    };
    assert_eq!(decay.max_anchors, 200);
    let Some(HistorySub::Decay(decay)) =
        history_of(&["ralph", "chat", "history", "decay", "--max-anchors", "50"]).stats
    else {
        panic!("expected decay");
    };
    assert_eq!(decay.max_anchors, 50);
}

#[test]
fn test_cli_chat_history_recall_without_words_still_errors() {
    let err = Cli::try_parse_from(["ralph", "chat", "history", "recall"]).unwrap_err();
    assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
}

#[test]
fn test_cli_chat_history_without_a_tool_errors() {
    assert!(Cli::try_parse_from(["ralph", "chat", "history"]).is_err());
}

#[test]
fn verify_accepts_agy() {
    assert!(Cli::try_parse_from(["ralph", "worker", "verify", "agy"]).is_ok());
}

#[test]
fn verify_yolo_requires_live() {
    assert!(Cli::try_parse_from(["ralph", "worker", "verify", "agy", "--yolo"]).is_err());
    assert!(Cli::try_parse_from(["ralph", "worker", "verify", "agy", "--live", "--yolo"]).is_ok());
}

#[test]
fn test_cli_web_defaults() {
    let Some(Commands::Web(web)) = Cli::try_parse_from(["ralph", "web"]).unwrap().command else {
        panic!("expected web");
    };
    assert_eq!(web.port, None);
    assert!(web.store.is_none());
}

#[test]
fn test_cli_web_takes_store_and_port() {
    let Some(Commands::Web(web)) =
        Cli::try_parse_from(["ralph", "web", "--store", "/s", "--port", "4000"])
            .unwrap()
            .command
    else {
        panic!("expected web");
    };
    assert_eq!(web.port, Some(4000));
    assert_eq!(web.store, Some(std::path::PathBuf::from("/s")));
}

#[test]
fn test_cli_web_rejects_bad_port() {
    assert!(Cli::try_parse_from(["ralph", "web", "--port", "70000"]).is_err());
    assert!(Cli::try_parse_from(["ralph", "web", "--port", "x"]).is_err());
}

#[test]
fn test_cli_web_tailscale_flag() {
    let Some(Commands::Web(web)) = Cli::try_parse_from(["ralph", "web", "--tailscale"])
        .unwrap()
        .command
    else {
        panic!("expected web");
    };
    assert!(web.tailscale);
    let Some(Commands::Web(web)) = Cli::try_parse_from(["ralph", "web"]).unwrap().command else {
        panic!("expected web");
    };
    assert!(!web.tailscale);
}

#[test]
fn view_takes_a_file_and_an_optional_store() {
    let view = |argv: &[&str]| match Cli::try_parse_from(argv).unwrap().command {
        Some(Commands::View(view)) => view,
        other => panic!("expected view, got {other:?}"),
    };
    let bare = view(&["ralph", "view", "my notes.md"]);
    assert_eq!(bare.file, "my notes.md");
    assert!(bare.store.is_none());
    let stored = view(&["ralph", "view", "--store", "/s", "a.md"]);
    assert_eq!(stored.store, Some(std::path::PathBuf::from("/s")));
    assert!(Cli::try_parse_from(["ralph", "view"]).is_err());
}

#[test]
fn test_cli_mute_parses_words_store_and_sound() {
    let parse = |argv: &[&str]| match Cli::try_parse_from(argv).unwrap().command {
        Some(Commands::Mute(args)) => args,
        other => panic!("expected mute, got {other:?}"),
    };
    let bare = parse(&["ralph", "mute"]);
    assert!(bare.words.is_empty());
    assert!(!bare.sound);
    assert!(bare.store.is_none());
    let until = parse(&[
        "ralph", "mute", "until", "14:30", "--sound", "--store", "/s",
    ]);
    assert_eq!(until.words, ["until", "14:30"]);
    assert!(until.sound);
    assert_eq!(until.store, Some(std::path::PathBuf::from("/s")));
    assert!(Cli::try_parse_from(["ralph", "mute", "--bogus"]).is_err());
}

#[test]
fn the_earlier_argument_is_read_back() {
    use ralph_core::chat_surf::Place;
    use ralph_core::chat_switch::{switch_argv, SwitchArgv, SwitchTarget};
    use ralph_core::chat_thread::{ThreadId, ThreadRef};
    use std::ffi::OsString;
    use std::path::PathBuf;

    let base = SwitchArgv {
        store: PathBuf::from("/s"),
        earlier: None,
        recent_history_tokens: None,
        wrap_width: None,
        skills: Vec::new(),
        permission_mode: None,
        worktree_dir: None,
        no_inbox_sound: false,
        no_inbox_notification: false,
        skip_summary: false,
    };
    for place in [Place::Main, Place::Thread(ThreadRef::parse("t1").unwrap())] {
        let opts = SwitchArgv {
            earlier: Some(place.clone()),
            ..base.clone()
        };
        let argv = std::iter::once(OsString::from("ralph")).chain(switch_argv(
            &opts,
            &SwitchTarget::Thread(ThreadId::parse("t2").unwrap()),
        ));
        let Some(Commands::Chat(chat)) = Cli::try_parse_from(argv).unwrap().command else {
            panic!("expected chat");
        };
        assert_eq!(chat.earlier, Some(place));
    }
    let argv =
        std::iter::once(OsString::from("ralph")).chain(switch_argv(&base, &SwitchTarget::Main));
    let Some(Commands::Chat(chat)) = Cli::try_parse_from(argv).unwrap().command else {
        panic!("expected chat");
    };
    assert_eq!(chat.earlier, None);
}

#[test]
fn open_accepts_a_store_and_optional_thread() {
    let args = ["ralph", "open", "A", "--store", "/s", "--thread", "auth"];
    assert!(Cli::try_parse_from(args).is_ok());
}

#[test]
fn open_defaults_to_dot_ralph_under_the_supplied_cwd() {
    use clap::CommandFactory;
    use ralph_core::serve::{resolve_serve_store, ServeMode};
    use std::path::{Path, PathBuf};
    let args = ["r", "open", "A"];
    let m = Cli::command().try_get_matches_from(args).unwrap();
    let sub = m.subcommand_matches("open").unwrap();
    let dir = sub.get_one::<PathBuf>("store").map(PathBuf::as_path);
    let cwd = Path::new("/r");
    let path = resolve_serve_store(dir, None, cwd, None, ServeMode::Utility);
    assert_eq!(path.unwrap(), cwd.join(".ralph"));
}

#[test]
fn open_rejects_bad_worker_ids_during_cli_parsing() {
    let err = Cli::try_parse_from(["ralph", "open", "bad/id"]).unwrap_err();
    assert!(err.to_string().contains("Worker id 'bad/id'"));
}

#[test]
fn open_completion_accepts_a_store_for_thread_names() {
    let args = ["r", "__complete-open", "threads", "--store", "/s"];
    assert!(Cli::try_parse_from(args).is_ok());
}

#[test]
fn open_completion_accepts_a_thread_for_live_worker_ids() {
    let args = [
        "r",
        "__complete-open",
        "workers",
        "--thread",
        "t",
        "--store",
        "/s",
    ];
    assert!(Cli::try_parse_from(args).is_ok());
}
