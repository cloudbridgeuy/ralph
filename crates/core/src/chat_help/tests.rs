use super::*;
use crate::chat_hold::HoldFilter;
use crate::chat_memory::Mode as ReadMode;
use crate::chat_mute::{parse_mute_args, parse_unmute_args, MuteCommand};
use crate::chat_process::SessionCost;
use crate::chat_runs::{runs, Runs};
use crate::chat_send_it::SendItSub;
use crate::chat_spec::Keyword;
use crate::chat_stage::{Kind as StageKind, StageVerb};
use crate::chat_status::{
    route_input, EmptySubmit, Route, ScheduleState, Status, WatchState, WorkerState,
};
use crate::chat_status::{HistoryFlag, InboxSub, WorkersSub};
use crate::chat_thread_cmd::{
    CloseFlag, LsFlag, MergeFlag, OpenFlag, ThreadSub, MERGED_FLAG, VIEW_FLAG,
};
use crate::chat_thread_model::THREAD_MODEL_ALIASES;
use crate::diff_command::DiffWord;
use crate::schedule_command::ScheduleSub;
use crate::status_mode::mode;
use crate::status_queue::QueueCell;
use crate::status_segments::{segments, Context};
use crate::watch_command::{WatchFlag, WatchSub};
use crate::worker_costs::views::View;
use crate::worker_costs::window::Window;
use std::collections::BTreeSet;
use std::mem::discriminant;

/// The exhaustive match stops compiling when `$ty` gains a variant not
/// named here; each named variant must then be in `$list`.
macro_rules! assert_lists_every {
    ($list:expr, $ty:ident { $($variant:ident),+ $(,)? }) => {{
        let _exhaustive = |value: $ty| match value {
            $($ty::$variant)|+ => {}
        };
        $(assert!(
            $list.contains(&$ty::$variant),
            concat!(stringify!($ty), "::", stringify!($variant), " is not listed")
        );)+
    }};
}

fn process(reset: Option<ResetReason>) -> ProcessCell {
    ProcessCell {
        reset,
        cost: Some(SessionCost {
            total: 4.12,
            delta: Some(0.31),
            missing: false,
        }),
        ..EXAMPLE_PROCESS
    }
}

fn full_status() -> Status {
    Status {
        unread: 2,
        closes: Vec::new(),
        workers: vec![WorkerState {
            id: "w1".into(),
            state: crate::workers_view::RowState::Live(crate::chat_status::WorkerActivity::Running),
        }],
        watches: vec![WatchState {
            id: "watch:w1".into(),
            left: Some("5m".into()),
        }],
        schedule: vec![ScheduleState {
            id: "nightly".into(),
            time: "23:00".into(),
        }],
        process: Some(process(None)),
        napping: false,
        queue: Some(QueueCell {
            running: true,
            count: 1,
            held: false,
        }),
        hold: None,
        stage: 0,
    }
}

fn has_row(text: &str, label: &str) -> bool {
    text.lines().any(|line| {
        line.strip_prefix(INDENT)
            .is_some_and(|rest| rest.starts_with(&format!("{label} ")))
    })
}

#[test]
fn lists_hold_every_variant() {
    assert_lists_every!(
        Command::ALL,
        Command {
            Help,
            Web,
            Inbox,
            Watch,
            Schedule,
            Diff,
            Tour,
            Workers,
            Open,
            Hold,
            Nudge,
            SendIt,
            Stage,
            Thread,
            Config,
            View,
            Rerender,
            Answer,
            Read,
            Zoom,
            Recall,
            Search,
            Rules,
            Mute,
            Info
        }
    );
    assert_lists_every!(
        MODES,
        Mode {
            Hold,
            Nap,
            Inbox,
            Work,
            Idle
        }
    );
    assert_lists_every!(
        RESETS,
        ResetReason {
            Tokens,
            Turns,
            Restart
        }
    );
}

#[test]
fn the_merge_view_row_uses_the_view_flag_constant() {
    let wide = help_text(2_000);
    assert!(
        wide.contains(&format!("/thread merge <name> {VIEW_FLAG}")),
        "{wide}"
    );
}

#[test]
fn the_ls_row_uses_the_merged_flag_constant() {
    let wide = help_text(2_000);
    assert!(
        wide.contains(&format!("/thread ls [{MERGED_FLAG}]")),
        "{wide}"
    );
}

#[test]
fn the_thread_open_row_says_it_opens_a_rex_block() {
    let wide = help_text(2_000);
    assert!(wide.contains("/thread open <name>"), "{wide}");
    assert!(wide.contains("new Rex block"), "{wide}");
    assert!(
        wide.contains("/thread open <name> [--new] [--auto-merge|--auto-drop] [--model <m>]"),
        "{wide}"
    );
}

#[test]
fn the_thread_pull_row_says_a_parked_thread_is_refused() {
    let wide = help_text(2_000);
    let row = wide
        .lines()
        .find(|line| line.trim_start().starts_with("/thread pull <name> "))
        .unwrap();
    assert!(row.contains("is merged, parked or unknown"), "{row}");
    assert!(!row.contains("works on a parked thread"), "{row}");
}

#[test]
fn the_thread_close_row_says_what_connect_does() {
    let wide = help_text(2_000);
    let row = wide
        .lines()
        .find(|line| line.trim_start().starts_with("/thread close "))
        .unwrap();
    assert!(
        row.contains("over --connect the client stays open, goes back to main and asks itself"),
        "{row}"
    );
    assert!(!row.contains("not served over --connect"), "{row}");
}

#[test]
fn the_thread_merge_row_says_a_parked_thread_is_refused() {
    let wide = help_text(2_000);
    let row = wide
        .lines()
        .find(|line| line.trim_start().starts_with("/thread merge <name> "))
        .unwrap();
    assert!(
        row.contains("when it is merged, parked or unknown"),
        "{row}"
    );
}

#[test]
fn the_send_it_rows_cover_every_form_including_templates() {
    let wide = help_text(2_000);
    for form in [
        "/send-it <instructions>",
        "/send-it status",
        "/send-it edit",
        "/send-it go",
        "/send-it off",
        "/send-it save <name> [<ticket>]",
        "/send-it templates",
        "/send-it <ticket> <name>",
    ] {
        assert!(wide.contains(form), "{form}");
    }
    assert!(wide.contains("typed at the prompt"));
    assert!(!wide.contains("countdown"));
}

#[test]
fn the_hold_row_names_the_auto_hold_setting() {
    assert!(help_text(160).contains("chat.auto_hold"));
}

#[test]
fn the_hold_row_describes_several_targets_and_the_bare_auto_hold() {
    let text = help_topic(Some("hold")).unwrap();
    assert!(has_row(&text, "/hold [<target> ...]"));
    for phrase in [
        "typed with several targets it holds only when every target is listed, otherwise it is a normal message",
        "one unknown target still arms the hold",
        "exactly /hold, /hold <target> or /hold <t1> <t2>",
    ] {
        assert!(text.contains(phrase), "{phrase}");
    }
}

#[test]
fn every_command_routes_locally_and_has_help() {
    let text = help_text(160);
    for command in Command::ALL {
        let route = route_input(command.name(), 0, &EmptySubmit::Inbox, &BTreeSet::new());
        assert!(
            !matches!(route, Route::Send(_)),
            "{} is not routed",
            command.name()
        );
        assert!(
            has_row(&text, command.name()),
            "{} has no help",
            command.name()
        );
    }
}

#[test]
fn mute_routes_run_in_the_client() {
    let route = |line| route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new());
    for (line, command) in [
        ("/mute 30m", parse_mute_args(" 30m")),
        ("/mute", parse_mute_args("")),
        (
            "/mute sound until 01:30",
            parse_mute_args(" sound until 01:30"),
        ),
        ("/mute status", MuteCommand::Status),
        ("/unmute", MuteCommand::Stop),
        ("/unmute now", parse_unmute_args(" now")),
    ] {
        let routed = route(line);
        assert_eq!(routed, Route::Mute(command), "{line}");
        assert_eq!(runs(&routed), Runs::Client, "{line}");
        assert!(routed.runs_mid_turn(), "{line}");
    }
    assert!(matches!(route("/muted"), Route::Mistyped(typo) if typo.draft() == "/mute"));
    assert!(matches!(route("/unmuted"), Route::Mistyped(typo) if typo.draft() == "/unmute"));
}

#[test]
fn help_routes_bare_or_a_known_topic_and_sends_the_rest() {
    let route = |line| route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new());
    assert_eq!(route("/help"), Route::Help(None));
    assert_eq!(route("  /help  "), Route::Help(None));
    assert_eq!(
        route("/help keys"),
        Route::Help(Some(Topic::Section(Section::Keys)))
    );
    assert_eq!(
        route("/help /diff"),
        Route::Help(Some(Topic::Section(Section::Command(Command::Diff))))
    );
    assert_eq!(
        route("/help config chat"),
        Route::Help(Some(Topic::Config(Some("chat".into()))))
    );
    for line in ["/help me fix the build", "/helpfoo"] {
        assert_eq!(route(line), Route::Send(line.into()));
    }
    assert!(
        matches!(route("/help x"), Route::Mistyped(typo) if typo.notice().starts_with("No help topic x. Topics: help, "))
    );
}

#[test]
fn only_bare_config_routes_to_config() {
    assert_eq!(
        route_input("/config", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::Config
    );
    assert_eq!(
        route_input("  /config  ", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::Config
    );
    for line in ["/config x", "/config show me", "/configfoo"] {
        assert_eq!(
            route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new()),
            Route::Send(line.into())
        );
    }
}

#[test]
fn no_line_exceeds_the_width() {
    for width in [80, 160] {
        for line in help_text(width).lines().chain(overview_text(width).lines()) {
            assert!(line.width() <= width, "{width} columns: {line}");
        }
    }
}

#[test]
fn wrapping_keeps_every_word() {
    let words = |width| {
        [help_text(width), overview_text(width)]
            .concat()
            .split_whitespace()
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    assert_eq!(words(80), words(160));
}

#[test]
fn every_built_segment_has_a_legend() {
    let built = segments(
        &full_status(),
        &Context {
            name: "a/b".into(),
            alias: Some("haiku".into()),
            ..Context::default()
        },
    );
    for segment in built {
        assert!(
            SEGMENTS
                .iter()
                .any(|kind| discriminant(kind) == discriminant(&segment.kind)),
            "{:?} has no /help legend",
            segment.kind
        );
    }
}

#[test]
fn every_mode_has_a_legend() {
    let statuses = [
        Status {
            hold: Some(HoldFilter::Any),
            ..full_status()
        },
        Status {
            napping: true,
            ..full_status()
        },
        full_status(),
        Status {
            unread: 0,
            ..full_status()
        },
        Status::default(),
    ];
    let text = help_text(160);
    for status in statuses {
        let current = mode(&status);
        assert!(MODES.contains(&current), "{current:?} has no /help legend");
        assert!(has_row(&text, current.label()));
    }
}

#[test]
fn process_legend_covers_every_part_of_the_real_cell() {
    let text = help_text(160);
    for reset in [None].into_iter().chain(RESETS.map(Some)) {
        let longest = process_variants(&process(reset)).remove(0);
        for part in longest.split(" · ") {
            let (part, rebuild) = part.strip_suffix('!').map_or((part, false), |p| (p, true));
            assert!(has_row(&text, part), "{part} has no legend row");
            assert!(!rebuild || has_row(&text, "!"), "! has no legend row");
        }
    }
}

#[test]
fn help_topic_without_topic_is_the_full_help() {
    let full = help_text(TOOL_WIDTH);
    assert_eq!(help_topic(None), Ok(full.clone()));
    assert_eq!(help_topic(Some("  ")), Ok(full));
}

#[test]
fn help_topic_selects_one_command_section() {
    for command in Command::ALL {
        let name = command.name();
        for topic in [name, topic_name(command), &name.to_uppercase()] {
            let text = help_topic(Some(topic)).unwrap();
            assert!(text.starts_with(&format!("{name}\n")), "{topic}");
            for (label, _) in command.usage() {
                assert!(has_row(&text, label), "{topic} lacks {label}");
            }
            let settings = usize::from(text.contains("Settings: "));
            assert_eq!(text.lines().count(), command.usage().len() + 1 + settings);
        }
    }
}

#[test]
fn inbox_help_explains_positions() {
    let text = help_topic(Some("inbox")).unwrap();
    assert!(text.contains("oldest first, from 1"));
    assert!(text.contains("move up after a send or a drop"));
}

#[test]
fn watch_help_explains_reports() {
    let text = help_topic(Some("watch")).unwrap();
    assert!(text.contains(&format!("last {} lines", crate::watch::TAIL_MAX_LINES)));
    for part in [
        "watch_timeout_secs",
        "watch:wN",
        "/inbox or /hold",
        "w1 or watch:w1",
        "watch_list",
        "watch_stop",
    ] {
        assert!(text.contains(part), "{part}");
    }
    assert!(has_row(&text, "/watch start --persistent ..."));
}

#[test]
fn diff_help_tells_last_from_ago() {
    let text = help_topic(Some("diff")).unwrap();
    assert!(has_row(&text, "/diff [last N]") && has_row(&text, "/diff ago N"));
    assert!(text.contains(&format!("last {} turns", crate::snapshot::KEEP_TURNS)));
    for part in [
        "ago 1 is the same as last 1",
        "not the live tree",
        "/diff turn 3",
    ] {
        assert!(text.contains(part), "{part}");
    }
}

#[test]
fn help_topic_points_to_matching_config_section() {
    assert!(help_topic(Some("workers"))
        .unwrap()
        .contains("Settings: help topic \"config workers\""));
    assert!(!help_topic(Some("inbox")).unwrap().contains("Settings:"));
}

#[test]
fn workers_help_lists_costs() {
    assert!(help_topic(Some("workers"))
        .unwrap()
        .contains("/workers costs"));
}

#[test]
fn unknown_help_topic_lists_every_command() {
    let error = help_topic(Some("nope")).unwrap_err();
    assert!(error.starts_with("Unknown help topic 'nope'."));
    for command in Command::ALL {
        assert!(error.contains(topic_name(command)));
    }
}

#[test]
fn help_tool_names_every_topic() {
    let tool = help_tool();
    assert_eq!(tool["name"], "help");
    let description = tool["description"].as_str().unwrap();
    assert!(description.contains(&topic_list()));
    assert!(tool["inputSchema"].get("required").is_none());
}

#[test]
fn config_sections_split_on_headings() {
    let doc = "## A\n### `[x]` - X\nbody\n#### sub\nmore\n### Other\nno\n### `[y.z]`\nyy\n";
    assert_eq!(
        config_sections(doc),
        [
            (
                "x".to_string(),
                "### `[x]` - X\nbody\n#### sub\nmore".to_string()
            ),
            ("y.z".to_string(), "### `[y.z]`\nyy".to_string()),
        ]
    );
}

#[test]
fn config_sections_cover_every_config_field() {
    let names: Vec<String> = config_sections(CONFIG_DOC)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    for field in [
        "theme", "chat", "mermaid", "cursor", "codex", "claude", "opencode", "changes", "wire",
        "tickets", "workers",
    ] {
        assert!(
            names
                .iter()
                .any(|name| name == field || name.starts_with(&format!("{field}."))),
            "{field}"
        );
    }
}

#[test]
fn config_help_selects_a_section_or_lists_them() {
    let path = Path::new("/x/ralph/config.toml");
    let overview = config_help(path, None, None).unwrap();
    assert!(!overview.contains("Store:"));
    assert!(overview.contains("/x/ralph/config.toml"));
    assert!(!overview.contains("Store config file:"));
    let layered = config_help(path, Some(Path::new("/s")), None).unwrap();
    assert!(layered.starts_with("Store: /s\nConfig file: /x/ralph/config.toml"));
    assert!(layered.contains("Store config file: /s/config.toml"));
    assert!(overview.contains("RALPH_CONFIG_DIR"));
    assert!(overview.contains("Configuration Precedence"));
    for (name, _) in config_sections(CONFIG_DOC) {
        assert!(overview.contains(&name), "{name}");
    }
    let chat = config_help(path, None, Some("[Chat]")).unwrap();
    assert!(chat.starts_with("### `[chat]`"));
    assert!(!chat.contains("`[cursor]`"));
    let error = config_help(path, None, Some("nope")).unwrap_err();
    assert!(error.contains("Unknown config section 'nope'") && error.contains("workers"));
}

#[test]
fn help_with_store_names_the_store_above_the_help() {
    let text = help_with_store(80, Path::new("/home/me/.ralph/chat"));
    assert!(text.starts_with("Store: /home/me/.ralph/chat\n\n"));
    assert!(text.ends_with(&overview_text(80)));
}

#[test]
fn config_topic_parses_section() {
    assert_eq!(config_topic(Some("config")), Some(None));
    assert_eq!(config_topic(Some(" Config  chat ")), Some(Some("chat")));
    assert_eq!(config_topic(Some("diff")), None);
    assert_eq!(config_topic(None), None);
}

#[test]
fn help_topic_images_returns_the_images_text() {
    for topic in ["images", "/Images"] {
        let text = help_topic(Some(topic)).unwrap();
        assert!(text.starts_with("Images\n"));
        assert!(text.contains("[image: alt (path)]"));
        assert!(text.contains("dim line with its full path"));
    }
}

#[test]
fn unknown_help_topic_lists_images() {
    let error = help_topic(Some("nope")).unwrap_err();
    assert!(error.contains(", images, config,"));
}

#[test]
fn history_help_rows_name_the_model_tools() {
    let text = help_text(400);
    for (label, tool) in [
        ("/read <id> [raw|summary] [--cursor <c>]", "read"),
        ("/zoom <id>", "zoom"),
        ("/recall <regex>", "recall"),
        ("/search <words> [--cursor <c>]", "search"),
    ] {
        assert!(has_row(&text, label), "{label}");
        let row = text.lines().find(|line| line.contains(label)).unwrap();
        assert!(row.contains(&format!("model's {tool} tool")), "{row}");
    }
}

#[test]
fn the_rules_help_row_names_the_main_era_command() {
    let text = help_text(2_000);
    let label = "/rules [--cursor <c>]";
    assert!(has_row(&text, label), "{label}");
    let row = text.lines().find(|line| line.contains(label)).unwrap();
    assert!(row.contains("--tag rule --in main"), "{row}");
    assert!(row.contains("starts no turn"), "{row}");
}

#[test]
fn the_direct_message_row_follows_the_nudge_rows() {
    let text = help_text(2_000);
    let rows: Vec<&str> = text.lines().collect();
    let direct = rows
        .iter()
        .position(|line| has_row(line, "@<id> <text>"))
        .expect("no @<id> <text> row");
    let nudge = rows
        .iter()
        .rposition(|line| has_row(line, "/nudge"))
        .unwrap();
    assert_eq!(direct, nudge + 1);
    for phrase in ["no model turn", "no cost", "@@", "queue"] {
        assert!(rows[direct].contains(phrase), "{phrase}");
    }
}

#[test]
fn the_schedule_help_explains_repeating_tasks() {
    let text = help_topic(Some("schedule")).unwrap();
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for part in [
        "repeating task with every",
        "daily HH:MM",
        "at least 10 min for a command",
        "60 min for a worker",
        "at most 5 repeating tasks",
        "you approve it once",
        "/schedule cancel <id>",
        "stops all further runs",
        "fires once, late, with no catch-up",
        "shows its repeat after the time left",
        "/schedule creates nothing",
    ] {
        assert!(flat.contains(part), "{part}: {flat}");
    }
}

fn listed<K: Keyword>() -> Vec<&'static str> {
    K::ALL.iter().copied().map(K::word).collect()
}

fn keywords(command: Command) -> Vec<&'static str> {
    match command {
        Command::Web => vec!["--tailscale", "--lan", "stop"],
        Command::Inbox => listed::<InboxSub>(),
        Command::Watch => [listed::<WatchSub>(), listed::<WatchFlag>()].concat(),
        Command::Schedule => listed::<ScheduleSub>(),
        Command::Diff => listed::<DiffWord>(),
        Command::Tour => listed::<crate::tour::command::Verb>(),
        Command::Workers => [listed::<WorkersSub>(), listed::<View>(), listed::<Window>()].concat(),
        Command::SendIt => listed::<SendItSub>(),
        Command::Stage => [listed::<StageVerb>(), listed::<StageKind>()].concat(),
        Command::Thread => [
            listed::<ThreadSub>(),
            listed::<LsFlag>(),
            listed::<CloseFlag>(),
            listed::<OpenFlag>(),
            listed::<MergeFlag>(),
            THREAD_MODEL_ALIASES.to_vec(),
        ]
        .concat(),
        Command::Read => [listed::<ReadMode>(), listed::<HistoryFlag>()].concat(),
        Command::Search | Command::Rules => listed::<HistoryFlag>(),
        Command::Help
        | Command::Hold
        | Command::Nudge
        | Command::Config
        | Command::View
        | Command::Rerender
        | Command::Answer
        | Command::Open
        | Command::Zoom
        | Command::Recall
        | Command::Mute
        | Command::Info => Vec::new(),
    }
}

#[test]
fn every_keyword_is_in_its_command_usage_rows() {
    for command in Command::ALL {
        let rows: Vec<&str> = command
            .usage()
            .iter()
            .flat_map(|(form, effect)| [form, effect])
            .flat_map(|text| text.split(|c: char| !c.is_alphanumeric() && c != '-'))
            .collect();
        for keyword in keywords(command) {
            assert!(rows.contains(&keyword), "{} {keyword}", command.name());
        }
    }
}

const GROUP_TITLES: [&str; 5] = [
    "Talk to workers",
    "Run and check work",
    "Threads",
    "Memory",
    "Look and settings",
];

fn bare_help(width: usize) -> String {
    help_with_store(width, Path::new("/s"))
}

fn entry_labels() -> Vec<&'static str> {
    Command::ALL
        .map(Command::name)
        .into_iter()
        .chain(["@<id> <text>"])
        .collect()
}

fn row_lines(text: &str, label: &str) -> Vec<usize> {
    text.lines()
        .enumerate()
        .filter(|(_, line)| {
            line.strip_prefix(INDENT)
                .is_some_and(|rest| rest.starts_with(&format!("{label} ")))
        })
        .map(|(index, _)| index)
        .collect()
}

#[test]
fn help_with_a_known_topic_routes_locally() {
    for line in [
        "/help keys",
        "/help /diff",
        "/help DIFF",
        "/help config chat",
    ] {
        let route = route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new());
        assert!(!matches!(route, Route::Send(_)), "{line} goes to the model");
    }
}

#[test]
fn help_topic_answers_keys_cells_and_status() {
    for (topic, want) in [
        ("keys", "Ctrl-G"),
        ("cells", "!!<command>"),
        ("status", "ctx 62%"),
    ] {
        assert!(
            help_topic(Some(topic)).is_ok_and(|text| text.contains(want)),
            "{topic} lacks {want}"
        );
    }
}

#[test]
fn unknown_help_topic_lists_keys_cells_status_images_and_config() {
    let error = help_topic(Some("nope")).unwrap_err();
    assert!(
        error.contains("keys, cells, status, images, config"),
        "{error}"
    );
}

#[test]
fn the_help_tool_description_names_keys_cells_and_status() {
    let tool = help_tool();
    let description = tool["description"].as_str().unwrap_or_default();
    for topic in ["`keys`", "`cells`", "`status`"] {
        assert!(description.contains(topic), "{topic}: {description}");
    }
}

#[test]
fn bare_help_fits_in_forty_two_lines_at_eighty_columns() {
    let lines = bare_help(80).lines().count();
    assert!(lines <= 42, "{lines} lines");
}

#[test]
fn bare_help_lists_every_command_exactly_once() {
    let text = bare_help(80);
    for label in entry_labels() {
        assert_eq!(row_lines(&text, label).len(), 1, "{label}");
    }
}

#[test]
fn every_bare_help_row_is_one_line_with_an_example_at_eighty_columns() {
    let text = bare_help(80);
    let lines: Vec<&str> = text.lines().collect();
    for label in entry_labels() {
        for index in row_lines(&text, label) {
            assert!(lines[index].contains("e.g. "), "{label} has no example");
            let next = lines.get(index + 1).copied().unwrap_or_default();
            assert!(!next.starts_with("   "), "{label} wraps: {next}");
        }
    }
}

#[test]
fn bare_help_shows_the_groups_in_order_then_the_topics() {
    let text = bare_help(80);
    let lines: Vec<&str> = text.lines().collect();
    let positions: Vec<Option<usize>> = GROUP_TITLES
        .iter()
        .map(|title| lines.iter().position(|line| line == title))
        .collect();
    assert!(positions.iter().all(Option::is_some), "{positions:?}");
    assert!(positions.is_sorted(), "{positions:?}");
    let last = lines.last().copied().unwrap_or_default();
    assert!(
        last.starts_with("Topics: ") || lines.iter().any(|line| line.starts_with("Topics: ")),
        "no topic pointer"
    );
    assert!(text.contains("keys, cells, status, images, config"));
}

#[test]
fn help_text_is_unchanged_for_the_model() {
    let text = help_text(TOOL_WIDTH);
    let titles = [
        "Commands (ralph answers these itself)",
        "Cells",
        "Keys at the prompt",
        "Keys with [chat] edit_mode = \"vi\"",
        "Keys during a turn",
        "Keys in the queue editor",
        "Status bar, left to right",
        "Mode block (first match wins)",
        "Process cell: ",
    ];
    let lines: Vec<&str> = text.lines().collect();
    let positions: Vec<Option<usize>> = titles
        .iter()
        .map(|title| lines.iter().position(|line| line.starts_with(title)))
        .collect();
    assert!(positions.iter().all(Option::is_some), "{positions:?}");
    assert!(positions.is_sorted(), "{positions:?}");
    assert_eq!(help_topic(None), Ok(text));
}

#[test]
fn local_help_config_names_the_config_file_and_the_main_store() {
    let store = Path::new("/home/me/.ralph/chat/threads/side");
    let config = Path::new("/cfg/config.toml");
    let text = local_help(Some(&Topic::Config(None)), 80, store, config);
    assert!(text.starts_with("Store: /home/me/.ralph/chat\nConfig file: /cfg/config.toml"));
    let unknown = local_help(Some(&Topic::Config(Some("nope".into()))), 80, store, config);
    assert!(unknown.starts_with("Unknown config section 'nope'"));
}

#[test]
fn agy_chat_help_resolves_chat_agy_and_lists_unique_sections() {
    let sections = config_sections(CONFIG_DOC);
    let names: Vec<&str> = sections.iter().map(|(name, _)| name.as_str()).collect();
    let unique: BTreeSet<&str> = names.iter().copied().collect();
    assert_eq!(names.len(), unique.len(), "duplicate sections: {names:?}");
    for expected in ["chat.agy", "chat.claude", "nap", "tag", "agy"] {
        assert!(names.contains(&expected), "missing {expected} in {names:?}");
    }
    let path = Path::new("/cfg/config.toml");
    let agy = config_help(path, None, Some("chat.agy")).unwrap();
    assert!(agy.starts_with("### `[chat.agy]`"), "{agy}");
    assert!(agy.contains("permission_mode"), "{agy}");
    assert!(agy.contains("model"), "{agy}");
    let claude = config_help(path, None, Some("chat.claude")).unwrap();
    assert!(claude.starts_with("### `[chat.claude]`"), "{claude}");
    assert!(claude.contains("permission_mode"), "{claude}");
    assert!(claude.contains("model"), "{claude}");
    for (topic, value) in [(None, "chat.fx"), (Some("chat"), "fx")] {
        assert!(config_help(path, None, topic).unwrap().contains(value));
    }
    let fx = config_help(path, None, Some("chat.fx")).unwrap();
    assert!(fx.starts_with("### `[chat.fx]`"), "{fx}");
    for value in "provider google model gemini-4-hydrogen effort low".split_whitespace() {
        assert!(fx.contains(value), "{value}: {fx}");
    }
}

#[test]
fn web_mcp_help_explains_access_and_risk() {
    for text in [
        help_tool()["description"].as_str().unwrap().to_string(),
        help_topic(None).unwrap(),
        help_topic(Some("web")).unwrap_or_default(),
    ] {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        for term in [
            "/web",
            "/web --tailscale",
            "/web --lan",
            "/web --lan <IP>",
            "/web stop",
            "HTTP",
            "token",
            "cookie",
            "store",
            "client",
            "browser",
        ] {
            assert!(text.contains(term), "missing {term}");
        }
    }
}

#[test]
fn web_guide_covers_access_and_lifetime() {
    let guide = include_str!("../../../../docs/guide/ralph-web.md");
    let generated = include_str!("../../../../docs/slash-commands.md");
    let terminal = local_help(
        Some(&Topic::Section(Section::Command(Command::Web))),
        2000,
        Path::new("/store"),
        Path::new("/config"),
    );
    assert!(guide.contains("survives same-root thread switches and closes"));
    assert!(guide.contains("client exit stops it"));
    for text in [generated, &terminal] {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(text.contains(
            "survives thread switches until /web stop, root store change or client exit"
        ));
    }
    for text in [guide, generated, &terminal] {
        let text = text.replace("&lt;", "<").replace("&gt;", ">");
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        for term in [
            "/web --tailscale",
            "/web --lan <IP>",
            "/web stop",
            "plaintext",
            "thread",
            "client",
        ] {
            assert!(text.contains(term), "missing {term}");
        }
    }
}

#[test]
fn switch_help_distinguishes_local_and_connected_workers() {
    let text = help_topic(Some("thread")).unwrap();
    let row = text
        .lines()
        .find(|line| line.contains("switch this chat to thread"))
        .unwrap();
    assert!(
        row.contains("local") && row.contains("workers") && row.contains("watches"),
        "{row}"
    );
    assert!(
        row.contains("--connect") && row.contains("serve") && row.contains("owns"),
        "{row}"
    );
}

#[test]
fn tour_help_says_it_works_over_connect() {
    let text = help_topic(Some("tour")).unwrap();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(!text.contains("unavailable over --connect"), "{text}");
    assert!(!text.contains("direct local bases only"), "{text}");
    for term in [
        "/tour list <worker>",
        "/tour search <words>",
        "refuses snapshots with an unknown base",
        "over --connect, serve writes the tour and your machine plays it",
        "use /diff worker <id> if unavailable",
    ] {
        assert!(text.contains(term), "missing {term}: {text}");
    }
}
