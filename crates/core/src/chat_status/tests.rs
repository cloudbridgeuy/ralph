use super::*;
use crate::changes::{ScopeQuery, TurnWindow};
use crate::diff_command::{DiffArgs, DiffTarget, WINDOW_USAGE};
use crate::worker_costs::args::CostsArgs;
use crate::worker_costs::views::View;
use crate::worker_costs::window::Window;
use crate::workers_view::RowState;

#[test]
fn fit_truncates_wide_chars_by_display_width() {
    let line = "📬 2 unread".to_string();
    for width in 0..=12 {
        let fitted = fit(vec![line.clone()], width);
        assert!(fitted.width() <= width, "width {width}: {fitted:?}");
    }
    assert_eq!(fit(vec![line], 1), "");
}

#[test]
fn watch_states_report_the_time_left() {
    use crate::watch::{WatchKind, WatchSpec};
    let now = chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    let spec = |id: &str, command: &str| WatchSpec {
        id: id.into(),
        command: command.into(),
        follow_up: None,
        kind: WatchKind::Normal,
        timeout: None,
        limit: None,
        cwd: None,
    };
    let saved = [
        SavedWatch::new(&spec("w1", "sleep 90"), now),
        SavedWatch::new(&spec("w2", "make"), now),
    ];
    assert_eq!(
        watch_states(&saved, now + chrono::Duration::seconds(30)),
        vec![
            WatchState {
                id: "w1".into(),
                left: Some("1m".into())
            },
            WatchState {
                id: "w2".into(),
                left: None
            }
        ]
    );
}

#[test]
fn watch_states_are_equal_one_second_apart_at_twelve_minutes() {
    use crate::watch::{WatchKind, WatchSpec};
    let now = chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    let spec = WatchSpec {
        id: "w1".into(),
        command: "sleep 3600".into(),
        follow_up: None,
        kind: WatchKind::Normal,
        timeout: None,
        limit: None,
        cwd: None,
    };
    let saved = [SavedWatch::new(&spec, now)];
    let at = |secs| watch_states(&saved, now + chrono::Duration::seconds(secs));
    assert_eq!(at(2870), at(2871));
    assert_eq!(at(2870)[0].left.as_deref(), Some("12m"));
}

#[test]
fn read_only_routes_and_non_merge_thread_ops_run_mid_turn() {
    let runs =
        |line: &str| route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new()).runs_mid_turn();
    for line in [
        "/inbox peek 1",
        "/inbox peek x",
        "/inbox list",
        "/inbox bogus a b",
        "/workers",
        "/workers w1",
        "/stage",
        "/stage raw",
        "/help",
        "/watch list",
        "/watch",
        "/diff last 0",
        "/diff \"x",
        "/thread ls",
        "/thread open a",
        "/thread open a --auto-merge --model sonnet",
        "/thread pull a",
        "/thread park a",
        "/thread revive a",
        "/thread drop a",
        "/thread bogus",
        "/thread switch",
    ] {
        assert!(runs(line), "{line}");
    }
    for line in [
        "/inbox",
        "/inbox next",
        "/inbox 2",
        "/inbox drop 1",
        "/watch stop w1",
        "/watch start sleep 5 -- done",
        "/diff HEAD",
        "/workers a b",
        "/hold",
        "/hold w1",
        "/view a.md",
        "/view",
        "/thread merge a",
        "/thread merge a --view",
        "/thread switch a",
        "/thread main",
        "!!ls",
        "hello",
        "",
    ] {
        assert!(!runs(line), "{line}");
    }
}

#[test]
fn route_input_parses_watch_commands() {
    assert_eq!(
        route_input("/watch list", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::Watch(WatchCommand::List)
    );
    assert_eq!(
        route_input("/watch", 3, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::Watch(WatchCommand::Usage)
    );
    assert_eq!(
        route_input(" /watch stop w1 ", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::Watch(WatchCommand::Stop("watch:w1".into()))
    );
    assert!(matches!(
        route_input(
            "/watch start --persistent sleep 5 -- done",
            0,
            &EmptySubmit::Inbox,
            &BTreeSet::new()
        ),
        Route::Watch(WatchCommand::Start(_))
    ));
    assert_eq!(
        route_input("/watchfoo", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::Send("/watchfoo".into())
    );
}

#[test]
fn route_input_parses_diff_commands() {
    let last = |count, extra: &[&str]| {
        Route::Diff(DiffArgs::Target(DiffTarget::Range {
            scope: ScopeQuery::Chat(TurnWindow::Last(count)),
            extra: extra.iter().map(|word| word.to_string()).collect(),
        }))
    };
    assert_eq!(
        route_input("/diff -U1 -- a", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        last(1, &["-U1", "--", "a"])
    );
    assert_eq!(
        route_input(
            " /diff -- \"a b\" ",
            3,
            &EmptySubmit::Inbox,
            &BTreeSet::new()
        ),
        last(1, &["--", "a b"])
    );
    assert_eq!(
        route_input("/diff", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        last(1, &[])
    );
    assert_eq!(
        route_input("/diff last 2", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        last(2, &[])
    );
    assert_eq!(
        route_input("/diff now -U1", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::Diff(DiffArgs::Target(DiffTarget::Now(vec!["-U1".into()])))
    );
    assert_eq!(
        route_input("/diff last 0", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::Diff(DiffArgs::Usage(WINDOW_USAGE))
    );
    assert_eq!(
        route_input("/diff 'a", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::Diff(DiffArgs::UnclosedQuote)
    );
    assert_eq!(
        route_input("/difffoo", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::Send("/difffoo".into())
    );
}

#[test]
fn route_input_parses_workers_commands() {
    let route = |line| route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new());
    assert_eq!(route("/workers"), Route::Workers(None));
    assert_eq!(route("  /workers  "), Route::Workers(None));
    assert_eq!(
        route("/workers GUZ-1"),
        Route::Workers(Some("GUZ-1".into()))
    );
    assert_eq!(
        route(" /workers   GUZ-1 "),
        Route::Workers(Some("GUZ-1".into()))
    );
    assert_eq!(
        route("/workers costs"),
        Route::WorkerCosts(CostsArgs::default())
    );
    assert_eq!(
        route("/workers costs x"),
        Route::Send("/workers costs x".into())
    );
    assert!(Route::WorkerCosts(CostsArgs::default()).runs_mid_turn());
}

#[test]
fn workers_costs_takes_a_view_and_a_window() {
    let route = |line| route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new());
    let costs = |view, window| Route::WorkerCosts(CostsArgs { view, window });
    assert_eq!(route("/workers costs role"), costs(View::Role, Window::All));
    assert_eq!(
        route("/workers costs today"),
        costs(View::HarnessModel, Window::Today)
    );
    assert_eq!(
        route("  /workers   costs  ticket   7d "),
        costs(View::Ticket, Window::Week)
    );
    assert_eq!(
        route("/workers costs harness all"),
        costs(View::Harness, Window::All)
    );
}

#[test]
fn workers_costs_with_bad_arguments_goes_to_the_model() {
    let route = |line| route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new());
    for line in [
        "/workers costs 30d",
        "/workers costs today role",
        "/workers costs role today more",
        "/workers costs Role",
    ] {
        assert_eq!(route(line), Route::Send(line.into()));
    }
}

#[test]
fn a_schedule_tag_routes_to_its_scheduled_worker() {
    let route = |line| route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new());
    assert_eq!(
        route("/workers schedule:nightly"),
        Route::Workers(Some("sched-nightly".into()))
    );
    assert_eq!(
        route("/workers schedule:"),
        Route::Workers(Some("schedule:".into()))
    );
}

#[test]
fn only_bare_or_one_token_workers_route_locally() {
    for line in ["/workers a b", "/workers a b c", "/workersfoo"] {
        assert_eq!(
            route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new()),
            Route::Send(line.into())
        );
    }
}

#[test]
fn route_input_parses_hold_commands() {
    let route = |line| route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new());
    assert_eq!(route("/hold"), Route::Hold(HoldFilter::Any));
    assert_eq!(route("  /hold  "), Route::Hold(HoldFilter::Any));
    assert_eq!(
        route("/hold GUZ-1"),
        Route::Hold(HoldFilter::Source("GUZ-1".into()))
    );
    assert_eq!(
        route(" /hold   watch:ci "),
        Route::Hold(HoldFilter::Source("watch:ci".into()))
    );
}

#[test]
fn several_hold_tokens_route_locally_only_when_every_one_is_listed() {
    let targets: BTreeSet<String> = ["a", "b", "watch:ci"].map(String::from).into();
    let route = |line| route_input(line, 0, &EmptySubmit::Inbox, &targets);
    assert_eq!(
        route("/hold a b"),
        Route::Hold(HoldFilter::Set(vec!["a".into(), "b".into()]))
    );
    assert_eq!(
        route("/hold  watch:ci   a "),
        Route::Hold(HoldFilter::Set(vec!["watch:ci".into(), "a".into()]))
    );
    assert_eq!(
        route("/hold a a"),
        Route::Hold(HoldFilter::Source("a".into()))
    );
    for line in [
        "/hold a x",
        "/hold x a",
        "/hold on, check the CI first",
        "/holdfoo",
        "/holdfoo a b",
    ] {
        assert_eq!(route(line), Route::Send(line.into()));
    }
}

#[test]
fn repeated_hold_tokens_still_need_listed_targets() {
    let targets: BTreeSet<String> = ["w1"].map(String::from).into();
    let route = |line| route_input(line, 0, &EmptySubmit::Inbox, &targets);
    assert_eq!(route("/hold hi hi"), Route::Send("/hold hi hi".into()));
    assert_eq!(
        route("/hold w1 w1"),
        Route::Hold(HoldFilter::Source("w1".into()))
    );
}

#[test]
fn a_single_unknown_hold_token_still_arms_a_source() {
    assert_eq!(
        route_input("/hold ghost", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::Hold(HoldFilter::Source("ghost".into()))
    );
}

#[test]
fn footer_shows_inbox_hint_only_with_mail() {
    assert!(!footer(0, 200).contains("/inbox"));
    assert_eq!(
        footer(2, 200),
        "Enter send · Ctrl+J newline · /inbox or Enter on empty prompt reads 2 reports · Ctrl+G editor · Ctrl+D quit\n"
    );
    assert!(footer(2, 90).contains("/inbox read 2 reports"));
    assert!((0..120).all(|w| footer(2, w).trim_end().width() <= w));
}

#[test]
fn empty_route_decides_from_mode_and_unread() {
    let phrase = || "continue".to_string();
    let send = || Route::Send(phrase());
    let read = || Route::ReadInbox(Selection::All);
    assert_eq!(empty_route(0, &EmptySubmit::Inbox), Route::Ignore);
    assert_eq!(empty_route(2, &EmptySubmit::Inbox), read());
    assert_eq!(empty_route(0, &EmptySubmit::InboxFirst(phrase())), send());
    assert_eq!(empty_route(2, &EmptySubmit::InboxFirst(phrase())), read());
    assert_eq!(empty_route(0, &EmptySubmit::Phrase(phrase())), send());
    assert_eq!(empty_route(2, &EmptySubmit::Phrase(phrase())), send());
}

#[test]
fn route_input_runs_double_bang_locally() {
    let route = |line: &str| route_input(line, 3, &EmptySubmit::Inbox, &BTreeSet::new());
    assert_eq!(route("!!ls"), Route::Shell("!!ls".into()));
    assert_eq!(route(" !!ls \n"), Route::Shell("!!ls".into()));
    assert_eq!(route("!!!x"), Route::Shell("!!!x".into()));
    assert_eq!(route("!ls"), Route::Send("!ls".into()));
    assert_eq!(route("!!"), Route::Send("!!".into()));
    assert_eq!(route("!!   "), Route::Send("!!".into()));
}

#[test]
fn route_input_sends_phrase_only_on_empty_line() {
    let phrase = EmptySubmit::Phrase("go".into());
    assert_eq!(
        route_input("  ", 3, &phrase, &BTreeSet::new()),
        Route::Send("go".into())
    );
    assert_eq!(
        route_input("hi", 3, &phrase, &BTreeSet::new()),
        Route::Send("hi".into())
    );
    assert_eq!(
        route_input("/inbox", 3, &phrase, &BTreeSet::new()),
        Route::ReadInbox(Selection::All)
    );
}

#[test]
fn route_input_decides_from_line_and_unread() {
    assert_eq!(
        route_input(" /inbox ", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::ReadInbox(Selection::All)
    );
    assert_eq!(
        route_input("  ", 3, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::ReadInbox(Selection::All)
    );
    assert_eq!(
        route_input("/inbox next", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::ReadInbox(Selection::Next)
    );
    assert_eq!(
        route_input("/inbox 2", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::ReadInbox(Selection::At("2".parse().unwrap()))
    );
    assert_eq!(
        route_input("", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::Ignore
    );
    assert_eq!(
        route_input(" hi ", 3, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::Send("hi".into())
    );
    assert_eq!(
        route_input("/inbox list", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::ListInbox
    );
    assert_eq!(
        route_input("/inbox peek 3", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::PeekInbox("3".parse().unwrap())
    );
    assert_eq!(
        route_input("/inbox drop 3", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::DropInbox("3".parse().unwrap())
    );
    for usage in [
        "/inbox drop x",
        "/inbox drop",
        "/inbox drop 1 2",
        "/inbox peek x",
        "/inbox peek",
        "/inbox foo",
        "/inbox list x",
        "/inbox peek 1 2",
        "/inbox 0",
        "/inbox x",
        "/inbox 2 3",
        "/inbox next 1",
    ] {
        assert_eq!(
            route_input(usage, 3, &EmptySubmit::Inbox, &BTreeSet::new()),
            Route::InboxUsage
        );
    }
    assert_eq!(
        route_input("/inboxfoo", 0, &EmptySubmit::Inbox, &BTreeSet::new()),
        Route::Send("/inboxfoo".into())
    );
}

#[test]
fn store_workers_keep_only_this_stores_sessions() {
    let listing = "ralph-p-A\t/s\tA\nralph-p-B\t/other\tB\nralph-p-C\t\tC\nralph-D\t/s\nmain\t/s\n";
    let ids = |store| -> Vec<String> {
        store_workers(listing, store)
            .into_iter()
            .map(|worker| worker.id().to_string())
            .collect()
    };
    assert_eq!(ids("/s"), vec!["A"]);
    assert_eq!(ids("/other"), vec!["B"]);
    assert!(store_workers("", "/s").is_empty());
}

#[test]
fn workers_come_from_prefixed_sessions_with_last_known_state() {
    let listing = "main\t/s\nralph-p-GUZ-2\t/s\tGUZ-2\nralph-p-GUZ-1\t/s\tGUZ-1\nralph-\t/s\t\n";
    let workers = store_workers(listing, "/s");
    let ids: Vec<&str> = workers.iter().map(Listed::id).collect();
    assert_eq!(ids, vec!["GUZ-1", "GUZ-2"]);
    let reports = [
        Report::from_worker(
            "GUZ-2",
            "a",
            crate::worker::ReportStatus::Question,
            "x".into(),
        ),
        Report::from_worker("GUZ-2", "b", crate::worker::ReportStatus::Done, "y".into()),
    ];
    let states = worker_states(
        &workers,
        &latest_states(&reports),
        &HashSet::new(),
        None,
        &HashSet::new(),
    );
    assert_eq!(states[0].state, RowState::Live(WorkerActivity::Running));
    assert_eq!(
        states[1].state,
        RowState::Live(WorkerActivity::Reported(ReportKind::Worker(
            crate::worker::ReportStatus::Done
        )))
    );
}

#[test]
fn store_workers_take_the_bare_id_from_the_id_tag() {
    let workers = store_workers("ralph-my-proj-GUZ-1\t/s\tGUZ-1\n", "/s");
    assert_eq!(
        workers,
        vec![Listed::Worker(RunningWorker {
            id: WorkerId::parse("GUZ-1").unwrap(),
            session: "ralph-my-proj-GUZ-1".into(),
            kind: HarnessId::ClaudeTmux,
            child: ChildState::Alive,
        })]
    );
}

#[test]
fn running_worker_loads_explicit_kinds() {
    for (name, kind) in [
        ("claude-tmux", HarnessId::ClaudeTmux),
        ("claude", HarnessId::Claude),
        ("cursor", HarnessId::Cursor),
        ("opencode", HarnessId::Opencode),
    ] {
        let record = serde_json::json!({
            "id": "A", "session": "", "opencode": false, "kind": name
        });
        let worker: RunningWorker = serde_json::from_value(record).unwrap();
        assert_eq!(worker.kind, kind);
        assert_eq!(serde_json::to_value(&worker).unwrap()["id"], "A");
        assert_eq!(serde_json::to_value(worker).unwrap()["kind"], kind.as_str());
    }
}

#[test]
fn a_record_without_kind_reads_as_headless_claude() {
    let worker: RunningWorker =
        serde_json::from_str(r#"{"id":"A","session":"s","opencode":false}"#).unwrap();
    assert_eq!(worker.kind, HarnessId::Claude);
}

#[test]
fn a_record_with_an_invalid_id_is_refused() {
    let record = r#"{"id":"bad_id","session":"s"}"#;
    assert!(serde_json::from_str::<RunningWorker>(record).is_err());
}

#[test]
fn orphan_hint_lists_ready_ids_without_a_session() {
    let running = [Listed::Worker(RunningWorker {
        id: WorkerId::parse("A").unwrap(),
        session: "ralph-p-A".into(),
        kind: HarnessId::ClaudeTmux,
        child: Default::default(),
    })];
    let ready = ["C".to_string(), "A".to_string(), "B".to_string()];
    let hint = orphan_hint(&ready, &running, &[], &[]).unwrap();
    assert!(hint.contains(": B, C."), "{hint}");
    assert!(hint.contains("nothing was removed"));
    assert_eq!(orphan_hint(&ready[1..2], &running, &[], &[]), None);
    assert_eq!(orphan_hint(&[], &running, &[], &[]), None);
}

#[test]
fn orphan_hint_skips_an_acp_alive_cursor_worker() {
    let running = [
        RunningWorker {
            id: WorkerId::parse("claude-up").unwrap(),
            session: "ralph-p-claude-up".into(),
            kind: HarnessId::ClaudeTmux,
            child: Default::default(),
        },
        RunningWorker::headless(WorkerId::parse("cursor-owned").unwrap(), HarnessId::Cursor),
    ]
    .map(Listed::Worker);
    let ready = [
        "cursor-live".to_string(),
        "cursor-dead".to_string(),
        "cursor-owned".to_string(),
        "claude-down".to_string(),
        "claude-up".to_string(),
    ];
    let alive = ["cursor-live".to_string()];
    let hint = orphan_hint(&ready, &running, &alive, &[]).unwrap();
    assert!(hint.contains("cursor-dead"), "{hint}");
    assert!(hint.contains("claude-down"), "{hint}");
    assert!(!hint.contains("cursor-live"), "{hint}");
    assert!(!hint.contains("cursor-owned"), "{hint}");
    assert!(!hint.contains("claude-up"), "{hint}");
    assert_eq!(
        orphan_hint(&["cursor-live".to_string()], &[], &alive, &[]),
        None
    );
}

#[test]
fn orphan_hint_skips_a_resumable_cursor_session_whose_agent_is_dead() {
    let ready = [
        "cursor-resume".to_string(),
        "cursor-gone".to_string(),
        "claude-down".to_string(),
    ];
    let resumable = ["cursor-resume".to_string()];
    let hint = orphan_hint(&ready, &[], &[], &resumable).unwrap();
    assert!(hint.contains("cursor-gone"), "{hint}");
    assert!(hint.contains("claude-down"), "{hint}");
    assert!(!hint.contains("cursor-resume"), "{hint}");
    assert_eq!(
        orphan_hint(&["cursor-resume".to_string()], &[], &[], &resumable),
        None
    );
}

#[test]
fn orphan_hint_lists_a_never_saved_cursor_worker() {
    let ready = [
        "cursor-new".to_string(),
        "cursor-live".to_string(),
        "cursor-resume".to_string(),
    ];
    let alive = ["cursor-live".to_string()];
    let resumable = ["cursor-resume".to_string()];
    let hint = orphan_hint(&ready, &[], &alive, &resumable).unwrap();
    assert!(hint.contains("cursor-new"), "{hint}");
    assert!(!hint.contains("cursor-live"), "{hint}");
    assert!(!hint.contains("cursor-resume"), "{hint}");
}

#[test]
fn opencode_workers_are_busy_while_their_session_is_active() {
    let worker = |id: &str, kind| RunningWorker {
        id: WorkerId::parse(id).unwrap(),
        session: format!("ralph-p-{id}"),
        kind,
        child: Default::default(),
    };
    let workers = [
        worker("busy", HarnessId::Opencode),
        worker("idle", HarnessId::Opencode),
        worker("done", HarnessId::Opencode),
        worker("redo", HarnessId::Opencode),
        worker("claude", HarnessId::ClaudeTmux),
    ]
    .map(Listed::Worker);
    let seen = HashMap::from([
        ("done".to_string(), ReportKind::parse("done").unwrap()),
        ("redo".to_string(), ReportKind::parse("done").unwrap()),
    ]);
    let active = HashSet::from(["ses_ralphbusy".to_string(), "ses_ralphredo".to_string()]);
    let states = |active| -> Vec<String> {
        worker_states(&workers, &seen, &HashSet::new(), active, &HashSet::new())
            .into_iter()
            .map(|worker| worker.state.to_string())
            .collect()
    };
    assert_eq!(
        states(Some(&active)),
        vec!["busy", "idle", "done", "busy", "running"]
    );
    assert_eq!(
        states(None),
        vec!["running", "running", "done", "done", "running"]
    );
}

#[test]
fn a_sent_message_drops_a_report_status_but_keeps_other_statuses() {
    let worker = |id: &str, kind| RunningWorker {
        id: WorkerId::parse(id).unwrap(),
        session: format!("ralph-p-{id}"),
        kind,
        child: Default::default(),
    };
    let workers = [
        worker("redone", HarnessId::ClaudeTmux),
        worker("quiet", HarnessId::ClaudeTmux),
        worker("checked", HarnessId::ClaudeTmux),
        worker("ask", HarnessId::ClaudeTmux),
        worker("busy", HarnessId::Opencode),
    ]
    .map(Listed::Worker);
    let seen = HashMap::from([
        ("redone".to_string(), ReportKind::parse("done").unwrap()),
        ("quiet".to_string(), ReportKind::parse("done").unwrap()),
        ("checked".to_string(), ReportKind::parse("check").unwrap()),
        ("ask".to_string(), ReportKind::parse("question").unwrap()),
        ("busy".to_string(), ReportKind::parse("done").unwrap()),
    ]);
    let sent: HashSet<String> = ["redone", "checked", "ask", "busy"]
        .map(String::from)
        .into();
    let active = HashSet::from(["ses_ralphbusy".to_string()]);
    let states: Vec<String> = worker_states(&workers, &seen, &sent, Some(&active), &HashSet::new())
        .into_iter()
        .map(|worker| worker.state.to_string())
        .collect();
    assert_eq!(states, vec!["running", "done", "check", "running", "busy"]);
}

#[test]
fn a_pending_permission_overrides_a_report_and_counts_as_running() {
    let workers = [Listed::Worker(RunningWorker {
        id: WorkerId::parse("w").unwrap(),
        session: "ralph-p-w".into(),
        kind: HarnessId::Cursor,
        child: Default::default(),
    })];
    let seen = HashMap::from([("w".to_string(), ReportKind::parse("question").unwrap())]);
    let blocked = HashSet::from(["w".to_string()]);
    let states = worker_states(&workers, &seen, &HashSet::new(), None, &blocked);
    assert_eq!(states[0].state, RowState::Live(WorkerActivity::Permission));
    assert!(states[0].is_running());
}

#[test]
fn an_exited_worker_shows_gone() {
    let workers = [Listed::Worker(RunningWorker {
        child: ChildState::Exited,
        ..RunningWorker::headless(WorkerId::parse("w").unwrap(), HarnessId::Cursor)
    })];
    let seen = HashMap::from([("w".to_string(), ReportKind::parse("done").unwrap())]);
    let blocked = HashSet::from(["w".to_string()]);
    let states = worker_states(&workers, &seen, &HashSet::new(), None, &blocked);
    assert_eq!(states[0].state, RowState::Gone);
    assert!(!states[0].is_running() && !states[0].is_blocked());
}

#[test]
fn schedule_states_list_armed_and_running_tasks_by_time_in_local_hours() {
    use crate::schedule::{Task, TaskKind, TaskStatus};
    let task = |id: &str, at: &str, status| Task {
        id: id.into(),
        kind: TaskKind::Command {
            command: "x".into(),
        },
        follow_up: None,
        at: chrono::DateTime::parse_from_rfc3339(at).unwrap().into(),
        timeout_secs: None,
        status,
        late: false,
        deadline: None,
        repeat: None,
    };
    let tasks = [
        task("b", "2026-01-01T12:00:00Z", TaskStatus::Pending),
        task("a", "2026-01-01T10:00:00Z", TaskStatus::Pending),
        task("p", "2026-01-01T09:00:00Z", TaskStatus::Proposed),
        task("r", "2026-01-01T08:00:00Z", TaskStatus::Running),
    ];
    let offset = chrono::FixedOffset::east_opt(3600).unwrap();
    let now = chrono::DateTime::parse_from_rfc3339("2026-01-01T07:00:00Z")
        .unwrap()
        .into();
    let state = |id: &str, time: &str| ScheduleState {
        id: id.into(),
        time: time.into(),
    };
    assert_eq!(
        schedule_states(&tasks, now, offset),
        [
            state("r", "09:00"),
            state("a", "11:00"),
            state("b", "13:00")
        ]
    );
    assert!(schedule_states(&[], now, offset).is_empty());
}

#[test]
fn schedule_states_mark_tasks_due_on_a_later_local_day() {
    use crate::schedule::{Task, TaskKind, TaskStatus};
    let task = |id: &str, at: &str| Task {
        id: id.into(),
        kind: TaskKind::Command {
            command: "x".into(),
        },
        follow_up: None,
        at: chrono::DateTime::parse_from_rfc3339(at).unwrap().into(),
        timeout_secs: None,
        status: TaskStatus::Pending,
        late: false,
        deadline: None,
        repeat: None,
    };
    let tasks = [
        task("today", "2026-01-01T22:30:00Z"),
        task("tomorrow", "2026-01-01T23:30:00Z"),
        task("later", "2026-01-04T08:00:00Z"),
        task("missed", "2025-12-31T08:00:00Z"),
    ];
    let offset = chrono::FixedOffset::east_opt(3600).unwrap();
    let now = chrono::DateTime::parse_from_rfc3339("2026-01-01T20:00:00Z")
        .unwrap()
        .into();
    let times: Vec<(String, String)> = schedule_states(&tasks, now, offset)
        .into_iter()
        .map(|state| (state.id, state.time))
        .collect();
    let pair = |id: &str, time: &str| (id.to_string(), time.to_string());
    assert_eq!(
        times,
        [
            pair("missed", "09:00"),
            pair("today", "23:30"),
            pair("tomorrow", "00:30+1d"),
            pair("later", "09:00+3d"),
        ]
    );
}

#[test]
fn schedule_routes_locally_and_only_list_runs_mid_turn() {
    use crate::schedule_command::ScheduleCommand;
    let route = |line| route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new());
    assert_eq!(route("/schedule"), Route::Schedule(ScheduleCommand::List));
    assert!(route("/schedule list").runs_mid_turn());
    assert!(route("/schedule x").runs_mid_turn());
    assert!(!route("/schedule cancel a").runs_mid_turn());
    assert_eq!(route("/schedulefoo"), Route::Send("/schedulefoo".into()));
}

#[test]
fn history_commands_route_to_the_model_tools() {
    use crate::chat_memory::parse_tool_call;
    use serde_json::json;
    let route = |line: &str| route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new());
    let tool = |name: &str, args: serde_json::Value| match parse_tool_call(name, &args) {
        Ok(call) => Route::History(call),
        Err(message) => Route::HistoryRefused {
            tool: crate::chat_memory::history_tool_named(name).unwrap(),
            message,
        },
    };
    assert_eq!(route("/read 4-7"), tool("read", json!({"id": "4-7"})));
    assert_eq!(
        route("/read 4-7 summary --cursor 5.0@7s"),
        tool(
            "read",
            json!({"id": "4-7", "mode": "summary", "cursor": "5.0@7s"})
        )
    );
    assert_eq!(route("/zoom 4-7"), tool("zoom", json!({"id": "4-7"})));
    assert_eq!(
        route(" /recall  fix  (the|a) build "),
        tool("recall", json!({"pattern": "fix  (the|a) build"}))
    );
    assert_eq!(
        route("/search rate limit \"retry after\""),
        tool("search", json!({"query": "rate limit \"retry after\""}))
    );
    assert_eq!(
        route("/search rate limit --cursor bogus"),
        tool("search", json!({"query": "rate limit", "cursor": "bogus"}))
    );
    assert_eq!(route("/readme"), Route::Send("/readme".into()));
}

#[test]
fn bad_history_arguments_route_to_an_error_not_a_message() {
    for line in [
        "/read",
        "/read x",
        "/read 4-7 summary extra",
        "/read 4-7 loud",
        "/zoom",
        "/recall",
        "/search",
        "/search --cursor 1",
    ] {
        let route = route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new());
        assert!(
            matches!(route, Route::HistoryRefused { .. }),
            "{line}: {route:?}"
        );
    }
}

#[test]
fn a_refused_history_line_names_its_tool() {
    use crate::chat_memory::HistoryTool;
    let tool = |line: &str| match route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new()) {
        Route::HistoryRefused { tool, .. } => tool,
        other => panic!("{line}: {other:?}"),
    };
    assert_eq!(tool("/read"), HistoryTool::Read);
    assert_eq!(tool("/zoom"), HistoryTool::Zoom);
    assert_eq!(tool("/recall"), HistoryTool::Recall);
    assert_eq!(tool("/search"), HistoryTool::Search);
}

#[test]
fn history_commands_run_mid_turn() {
    for line in ["/read 1", "/zoom 1", "/recall x", "/search x", "/read"] {
        assert!(
            route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new()).runs_mid_turn(),
            "{line}"
        );
    }
}

fn rules_call(cursor: Option<&str>) -> Route {
    Route::History(crate::chat_memory::history_tool("search", "", cursor, Some("rule")).unwrap())
}

#[test]
fn rules_routes_to_a_tag_only_search() {
    let route = |line| route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new());
    assert_eq!(route("/rules"), rules_call(None));
    assert_eq!(route("  /rules  "), rules_call(None));
}

#[test]
fn rules_passes_a_trailing_cursor() {
    let route = |line| route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new());
    let cursor = "5.10.00000000000000ff";
    assert_eq!(
        route(&format!("/rules --cursor {cursor}")),
        rules_call(Some(cursor))
    );
}

#[test]
fn rules_with_words_is_refused_with_usage() {
    use crate::chat_memory::HistoryTool;
    for line in ["/rules foo", "/rules --cursor", "/rules a --cursor 1"] {
        match route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new()) {
            Route::HistoryRefused { tool, message } => {
                assert_eq!(tool, HistoryTool::Search, "{line}");
                assert_eq!(message, "Usage: /rules [--cursor <c>]", "{line}");
            }
            other => panic!("{line}: {other:?}"),
        }
    }
}

#[test]
fn rules_runs_mid_turn() {
    for line in ["/rules", "/rules --cursor 1", "/rules foo"] {
        assert!(
            route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new()).runs_mid_turn(),
            "{line}"
        );
    }
}

#[test]
fn rules_is_not_matched_inside_another_word() {
    let route = route_input("/rulesx", 0, &EmptySubmit::Inbox, &BTreeSet::new());
    assert_eq!(route, Route::Send("/rulesx".into()));
}

#[test]
fn route_input_parses_send_it_commands() {
    let route = |line| route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new());
    for (line, command) in [
        ("/send-it", SendItCommand::Usage),
        ("  /send-it  ", SendItCommand::Usage),
        ("/send-it off", SendItCommand::Off),
        ("/send-it go", SendItCommand::Go),
        ("/send-it templates", SendItCommand::Templates),
        (
            "/send-it ship GUZ-1162",
            SendItCommand::Propose("ship GUZ-1162".into()),
        ),
    ] {
        assert_eq!(route(line), Route::SendIt(command), "{line}");
    }
    assert_eq!(route("/send-itx"), Route::Send("/send-itx".into()));
}

#[test]
fn send_it_never_runs_mid_turn() {
    for command in [SendItCommand::Status, SendItCommand::Go] {
        assert!(!Route::SendIt(command).runs_mid_turn());
    }
}

#[test]
fn a_valid_switch_waits_for_the_turn_and_a_usage_error_prints_at_once() {
    use crate::chat_switch::SwitchTarget;
    let switch = |parsed| Route::Switch {
        parsed,
        line: String::new(),
    };
    assert!(!switch(Ok(SwitchTarget::Main)).runs_mid_turn());
    assert!(switch(Err("usage".into())).runs_mid_turn());
}

#[test]
fn route_input_parses_view_commands() {
    let route = |line: &str| route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new());
    assert_eq!(route("/view"), Route::View(ViewArgs::Usage));
    assert_eq!(
        route("/view docs/a b.md"),
        Route::View(ViewArgs::File("docs/a b.md".to_string()))
    );
    assert_eq!(
        route("/viewer a.md"),
        Route::Send("/viewer a.md".to_string())
    );
}
