use super::*;

#[test]
fn bare_view_is_usage_and_the_rest_of_the_line_is_the_path() {
    assert_eq!(ViewRequest::parse(""), Err(ViewUsage));
    assert_eq!(ViewRequest::parse("   "), Err(ViewUsage));
    assert_eq!(ViewUsage.to_string(), VIEW_USAGE);
    let request = ViewRequest::parse(" docs/my notes.md ").unwrap();
    assert_eq!(request.path.as_str(), "docs/my notes.md");
    assert_eq!(request.mode, ViewMode::Default);
}

#[test]
fn a_readable_markdown_file_is_not_refused() {
    for name in ["a.md", "b.MD", "c.markdown", "d.Markdown"] {
        let kind = FileKind::File { bytes: 10 };
        assert_eq!(view_refusal(Path::new(name), kind), None, "{name}");
    }
    let limit = FileKind::File {
        bytes: MAX_VIEW_BYTES,
    };
    assert_eq!(view_refusal(Path::new("a.md"), limit), None);
}

#[test]
fn missing_and_directory_paths_say_so_first() {
    assert_eq!(
        view_refusal(Path::new("gone.md"), FileKind::Missing).as_deref(),
        Some("/view: no such file: gone.md")
    );
    assert_eq!(
        view_refusal(Path::new("docs"), FileKind::Dir).as_deref(),
        Some("/view: docs is a directory")
    );
}

#[test]
fn other_files_and_oversized_files_are_refused() {
    let small = FileKind::File { bytes: 1 };
    for name in ["notes.txt", "README", "a.md.bak"] {
        assert_eq!(
            view_refusal(Path::new(name), small).as_deref(),
            Some(format!("/view shows .md and .markdown files: {name}").as_str()),
        );
    }
    let big = FileKind::File {
        bytes: MAX_VIEW_BYTES + 1,
    };
    assert_eq!(
        view_refusal(Path::new("big.md"), big).as_deref(),
        Some("/view: big.md is 2097153 bytes; the limit is 2097152")
    );
}

#[test]
fn relative_image_paths_resolve_from_the_file_directory() {
    let text = "intro ![logo](img/logo.png) and ![abs](/tmp/a.png)\n![home](~/b.png)\n";
    assert_eq!(
        rebase_images(text, Path::new("/docs")),
        "intro ![logo](/docs/img/logo.png) and ![abs](/tmp/a.png)\n![home](~/b.png)\n"
    );
}

#[test]
fn images_in_code_and_remote_images_stay_as_written() {
    let text = "`![a](x.png)` ![r](https://e.com/r.png)\n```md\n![b](y.png)\n```\nend\n";
    assert_eq!(rebase_images(text, Path::new("/docs")), text);
}

#[test]
fn text_without_images_is_unchanged() {
    let text = "# Title\n\nplain *text*\n";
    assert_eq!(rebase_images(text, Path::new("/docs")), text);
}

fn entry(name: &str, is_dir: bool) -> DirEntry {
    DirEntry {
        name: name.to_string(),
        is_dir,
    }
}

#[test]
fn path_query_splits_the_typed_path_at_the_last_slash() {
    let line = "/view docs/my no";
    assert_eq!(
        view_path_query(line, line.len()),
        Some(PathQuery {
            span: 6..16,
            dir: "docs/".to_string(),
            prefix: "my no".to_string(),
        })
    );
    assert_eq!(
        view_path_query("/view ", 6),
        Some(PathQuery {
            span: 6..6,
            dir: String::new(),
            prefix: String::new(),
        })
    );
    assert_eq!(
        view_path_query("  /view ~/a", 11).map(|query| query.dir),
        Some("~/".to_string())
    );
    assert_eq!(view_path_query("/view", 5), None);
    assert_eq!(view_path_query("/viewer a", 9), None);
    assert_eq!(view_path_query("/hold a", 7), None);
}

#[test]
fn path_completion_offers_dirs_and_markdown_files_that_match() {
    let query = view_path_query("/view docs/R", 12).unwrap();
    let entries = [
        entry("README.md", false),
        entry("Rules.MARKDOWN", false),
        entry("Run.rs", false),
        entry("Recipes", true),
        entry("notes.md", false),
        entry(".Rhidden.md", false),
    ];
    let completion = view_path_completion(&query, &entries);
    assert_eq!(completion.span, 6..12);
    assert_eq!(
        completion.values,
        ["docs/README.md", "docs/Recipes/", "docs/Rules.MARKDOWN"]
    );
}

#[test]
fn hidden_entries_show_only_for_a_dot_prefix() {
    let entries = [
        entry(".notes.md", false),
        entry(".git", true),
        entry("a.md", false),
    ];
    let all = view_path_completion(&view_path_query("/view ", 6).unwrap(), &entries);
    assert_eq!(all.values, ["a.md"]);
    let dotted = view_path_completion(&view_path_query("/view .", 7).unwrap(), &entries);
    assert_eq!(dotted.values, [".git/", ".notes.md"]);
}

fn pager(program: &str, args: &[&str]) -> ViewPager {
    ViewPager::Command(PagerCommand {
        program: program.to_string(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
    })
}

#[test]
fn view_pager_defaults_to_less_raw_for_inline() {
    assert_eq!(
        resolve_view_pager(None, ViewTarget::Inline),
        (pager("less", &["-r"]), None)
    );
}

#[test]
fn view_pager_defaults_to_direct_for_rex_views() {
    for placement in [RexPlacement::Pane, RexPlacement::Float] {
        assert_eq!(
            resolve_view_pager(None, ViewTarget::Rex(placement)),
            (ViewPager::Direct, None),
            "{placement:?}"
        );
    }
}

#[test]
fn view_pager_none_prints_direct() {
    for target in [
        ViewTarget::Inline,
        ViewTarget::Rex(RexPlacement::Pane),
        ViewTarget::Rex(RexPlacement::Float),
    ] {
        assert_eq!(
            resolve_view_pager(Some(" none "), target),
            (ViewPager::Direct, None),
            "{target:?}"
        );
    }
}

#[test]
fn explicit_view_pager_always_wins_and_splits_arguments() {
    for target in [
        ViewTarget::Inline,
        ViewTarget::Rex(RexPlacement::Pane),
        ViewTarget::Rex(RexPlacement::Float),
    ] {
        assert_eq!(
            resolve_view_pager(Some(" bat  --paging=always -p "), target),
            (pager("bat", &["--paging=always", "-p"]), None),
            "{target:?}"
        );
        assert_eq!(
            resolve_view_pager(Some("less -r"), target),
            (pager("less", &["-r"]), None),
            "{target:?}"
        );
    }
}

#[test]
fn an_empty_view_pager_warns_and_uses_the_default() {
    for empty in ["", "  "] {
        let (resolved, warning) = resolve_view_pager(Some(empty), ViewTarget::Inline);
        assert_eq!(resolved, pager("less", &["-r"]), "{empty:?}");
        assert!(warning.is_some_and(|w| w.contains("view_pager") && w.contains("\"less -r\"")));
    }
    for placement in [RexPlacement::Pane, RexPlacement::Float] {
        for empty in ["", "  "] {
            let (resolved, warning) = resolve_view_pager(Some(empty), ViewTarget::Rex(placement));
            assert_eq!(resolved, ViewPager::Direct, "{placement:?} {empty:?}");
            assert!(warning.is_some_and(|w| w.contains("view_pager") && w.contains("\"none\"")));
        }
    }
}

#[test]
fn output_that_is_not_a_terminal_is_printed_without_pager_or_wait() {
    for resolved in [ViewPager::Direct, pager("less", &["-r"])] {
        for stdin_tty in [true, false] {
            assert_eq!(show_plan(&resolved, stdin_tty, Stdout::NotTty), Show::Print);
        }
    }
}

#[test]
fn direct_output_waits_only_when_keys_can_be_read() {
    let direct = ViewPager::Direct;
    assert_eq!(show_plan(&direct, true, Stdout::Tty), Show::PrintAndWait);
    assert_eq!(show_plan(&direct, false, Stdout::Tty), Show::Print);
    let less = pager("less", &["-r"]);
    for stdin_tty in [true, false] {
        let plan = show_plan(&less, stdin_tty, Stdout::Tty);
        assert!(
            matches!(plan, Show::Page(command) if command.program == "less"),
            "{plan:?}"
        );
    }
}

#[test]
fn q_and_ctrl_c_quit_the_wait() {
    for key in [&b"q"[..], b"qq", b"\x03"] {
        assert!(quits(key), "{key:?}");
    }
    for key in [&b""[..], b"x", b"\r", b"\x1b[B", b"\x1bq"] {
        assert!(!quits(key), "{key:?}");
    }
}

fn site() -> ViewSite {
    ViewSite {
        block: RexBlock::parse("block:1").unwrap(),
        exe: "/bin/ralph".to_string(),
        cwd: "/w d".to_string(),
        store: "/w d/.ralph".to_string(),
    }
}

#[test]
fn view_target_defaults_to_inline() {
    assert_eq!(ViewTarget::default(), ViewTarget::Inline);
    for configured in [None, Some("inline")] {
        assert_eq!(
            resolve_view_target(configured),
            (ViewTarget::Inline, None),
            "{configured:?}"
        );
    }
}

#[test]
fn view_target_reads_rex_pane() {
    assert_eq!(
        resolve_view_target(Some(" rex-pane ")),
        (ViewTarget::Rex(RexPlacement::Pane), None)
    );
}

#[test]
fn view_target_reads_rex_float() {
    assert_eq!(
        resolve_view_target(Some("rex-float")),
        (ViewTarget::Rex(RexPlacement::Float), None)
    );
}

#[test]
fn unknown_view_target_warns_and_stays_inline() {
    let (target, warning) = resolve_view_target(Some("tab"));
    assert_eq!(target, ViewTarget::Inline);
    assert!(warning.is_some_and(|w| w.contains("\"tab\"")));
}

#[test]
fn only_a_rex_target_on_a_terminal_gets_a_view_host() {
    for placement in [RexPlacement::Pane, RexPlacement::Float] {
        let target = ViewTarget::Rex(placement);
        assert_eq!(
            view_host(target, Stdout::Tty, Some(site())),
            Some(ViewHost {
                placement,
                site: site()
            })
        );
        assert_eq!(view_host(target, Stdout::Tty, None), None);
        assert_eq!(view_host(target, Stdout::NotTty, Some(site())), None);
    }
    for stdout in [Stdout::Tty, Stdout::NotTty] {
        assert_eq!(view_host(ViewTarget::Inline, stdout, Some(site())), None);
    }
}

#[test]
fn view_split_runs_ralph_view_on_the_absolute_path_with_the_chat_store() {
    assert_eq!(
        view_split_argv(&site(), Path::new("/docs/my notes.md")),
        [
            "split",
            "-b",
            "block:1",
            "--label",
            "view my notes.md",
            "-c",
            "/w d",
            "--interactive",
            "--",
            "/bin/ralph",
            "view",
            "--store",
            "/w d/.ralph",
            "/docs/my notes.md",
        ]
    );
}

#[test]
fn view_split_argv_sets_no_environment_variable() {
    let argv = view_split_argv(&site(), Path::new("/a.md"));
    assert!(
        !argv
            .iter()
            .any(|word| ["env", "-e", "--env"].contains(&word.as_str()) || word.contains("RALPH_")),
        "{argv:?}"
    );
}

#[test]
fn a_failed_split_notice_is_one_line() {
    assert_eq!(
        view_split_notice("rex split failed: no room\nsecond line"),
        "/view: rex split failed: no room; showing inline"
    );
}

#[test]
fn leading_or_trailing_inline_flag_forces_inline() {
    for (input, expected) in [
        ("--inline a.md", "a.md"),
        ("a.md --inline", "a.md"),
        ("docs/my notes.md --inline", "docs/my notes.md"),
        (" --inline  docs/my notes.md ", "docs/my notes.md"),
        ("--inline a.md --inline", "a.md"),
        (" docs/my notes.md   --inline ", "docs/my notes.md"),
    ] {
        let request = ViewRequest::parse(input).unwrap();
        assert_eq!(request.path.as_str(), expected, "{input:?}");
        assert!(!request.path.as_str().is_empty(), "{input:?}");
        assert_eq!(
            request.path.as_str(),
            request.path.as_str().trim(),
            "{input:?}"
        );
        assert_eq!(request.mode, ViewMode::Inline, "{input:?}");
    }
    for usage in ["", "   ", "--inline", "--inline   ", "--inline --inline"] {
        assert_eq!(ViewRequest::parse(usage), Err(ViewUsage), "{usage:?}");
    }
    for path in [
        "--inline.md",
        "a.md --inlined",
        "a--inline",
        "--inlined a.md",
    ] {
        let request = ViewRequest::parse(path).unwrap();
        assert_eq!(request.path.as_str(), path, "{path:?}");
        assert_eq!(request.mode, ViewMode::Default, "{path:?}");
    }
}

#[test]
fn completion_after_the_inline_flag_completes_the_path() {
    let line = "/view --inline docs/R";
    let query = view_path_query(line, line.len()).unwrap();
    assert_eq!(query.span, 15..line.len());
    assert_eq!((query.dir.as_str(), query.prefix.as_str()), ("docs/", "R"));
    let empty = view_path_query("/view --inline ", 15).unwrap();
    assert_eq!(empty.span, 15..15);
    assert_eq!((empty.dir.as_str(), empty.prefix.as_str()), ("", ""));
}

#[test]
fn view_float_opens_a_focused_centred_layer_running_ralph_view() {
    let location = parse_rex_location(
        r#"{"account":"a","session_id":"session:1","window_id":"window:2","block_id":"block:1"}"#,
    )
    .unwrap();
    let argv = view_float_argv(&site(), &location, Path::new("/docs/my notes.md"));
    assert_eq!(argv[..3], ["api", "call", "session.new_layer"]);
    assert_eq!(argv.len(), 4);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&argv[3]).unwrap(),
        serde_json::json!({
            "session_id": "session:1",
            "window_id": "window:2",
            "bounds": [0.05, 0.05, 0.9, 0.9],
            "focus": true,
            "layout": {"block": {
                "flavor": "com.superlogical.terminal.shell",
                "label": "view my notes.md",
                "options": {
                    "command": ["/bin/ralph", "view", "--store", "/w d/.ralph", "/docs/my notes.md"],
                    "cwd": "/w d",
                    "interactive": true
                }
            }}
        })
    );
}

#[test]
fn focused_float_preserves_argv_and_cwd() {
    let location =
        parse_rex_location(r#"{"session_id":"session:1","window_id":"window:2"}"#).unwrap();
    let command = vec!["/bin/my tool".to_string(), "a '$HOME; b".to_string()];
    let argv = focused_float_argv(&location, "tour label", &command, "/work dir/$here");
    assert_eq!(argv.len(), 4);
    assert_eq!(argv[..3], ["api", "call", "session.new_layer"]);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&argv[3]).unwrap(),
        serde_json::json!({
            "session_id": "session:1",
            "window_id": "window:2",
            "bounds": [0.05, 0.05, 0.9, 0.9],
            "focus": true,
            "layout": {"block": {
                "flavor": "com.superlogical.terminal.shell",
                "label": "tour label",
                "options": {
                    "command": ["/bin/my tool", "a '$HOME; b"],
                    "cwd": "/work dir/$here",
                    "interactive": true
                }
            }}
        })
    );
}

#[test]
fn whoami_without_a_window_is_an_error() {
    for output in [r#"{"session_id":"session:1"}"#, "not json"] {
        let error = parse_rex_location(output).unwrap_err();
        assert!(error.starts_with("rex whoami"), "{error}");
    }
}
