use super::*;
use crate::worker::{NoticeSender, WorkerId};
use crate::workers_view::RowState;

#[test]
fn workers_show_their_last_known_state() {
    let workers = ["GUZ-1", "GUZ-2"].map(|id| Listed::headless(id, HarnessId::Claude));
    let reports = [
        Report::from_worker(
            &WorkerId::parse("GUZ-2").unwrap(),
            chrono::DateTime::UNIX_EPOCH,
            crate::worker::ReportStatus::Question,
            "x".into(),
        ),
        Report::from_worker(
            &WorkerId::parse("GUZ-2").unwrap(),
            chrono::DateTime::UNIX_EPOCH,
            crate::worker::ReportStatus::Done,
            "y".into(),
        ),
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
fn running_worker_loads_explicit_kinds() {
    for (name, kind) in [
        ("claude", HarnessId::Claude),
        ("cursor", HarnessId::Cursor),
        ("opencode", HarnessId::Opencode),
    ] {
        let record = serde_json::json!({
            "id": "A", "opencode": false, "kind": name
        });
        let worker: RunningWorker = serde_json::from_value(record).unwrap();
        assert_eq!(worker.kind, kind);
        assert_eq!(serde_json::to_value(&worker).unwrap()["id"], "A");
        assert_eq!(serde_json::to_value(worker).unwrap()["kind"], kind.as_str());
    }
}

#[test]
fn a_record_without_kind_reads_as_headless_claude() {
    let worker: RunningWorker = serde_json::from_str(r#"{"id":"A","opencode":false}"#).unwrap();
    assert_eq!(worker.kind, HarnessId::Claude);
}

#[test]
fn a_record_with_an_invalid_id_is_refused() {
    let record = r#"{"id":"bad_id"}"#;
    assert!(serde_json::from_str::<RunningWorker>(record).is_err());
}

#[test]
fn orphan_hint_lists_ready_ids_without_a_session() {
    let running = [Listed::Worker(RunningWorker {
        id: WorkerId::parse("A").unwrap(),
        kind: HarnessId::Claude,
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
fn the_leftover_hint_does_not_name_tmux() {
    let hint = orphan_hint(&["A".to_string()], &[], &[], &[]).unwrap();
    assert!(!hint.contains("tmux"), "{hint}");
}

#[test]
fn orphan_hint_skips_an_acp_alive_cursor_worker() {
    let running = [
        RunningWorker {
            id: WorkerId::parse("claude-up").unwrap(),
            kind: HarnessId::Claude,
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
        kind,
        child: Default::default(),
    };
    let workers = [
        worker("busy", HarnessId::Opencode),
        worker("idle", HarnessId::Opencode),
        worker("done", HarnessId::Opencode),
        worker("redo", HarnessId::Opencode),
        worker("claude", HarnessId::Claude),
    ]
    .map(Listed::Worker);
    let seen = HashMap::from([
        (
            WorkerId::parse("done").unwrap(),
            ReportKind::parse("done").unwrap(),
        ),
        (
            WorkerId::parse("redo").unwrap(),
            ReportKind::parse("done").unwrap(),
        ),
    ]);
    let active = HashSet::from(["ses_ralphbusy", "ses_ralphredo"].map(SessionId::new));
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

fn state_with_active_session(session: &str) -> String {
    let workers = [Listed::headless("w1", HarnessId::Opencode)];
    let active = HashSet::from([SessionId::new(session)]);
    let none = HashSet::new();
    worker_states(&workers, &HashMap::new(), &none, Some(&active), &none)[0]
        .state
        .to_string()
}

#[test]
fn an_active_fresh_session_marks_its_worker_busy() {
    let state = state_with_active_session("ses_ralphw1_0123456789abcdef");
    assert_eq!(state, "busy");
}

#[test]
fn an_active_old_style_session_still_marks_its_worker_busy() {
    assert_eq!(state_with_active_session("ses_ralphw1"), "busy");
    assert_eq!(state_with_active_session("ses_ralphw10"), "idle");
}

#[test]
fn a_sent_message_drops_a_report_status_but_keeps_other_statuses() {
    let worker = |id: &str, kind| RunningWorker {
        id: WorkerId::parse(id).unwrap(),
        kind,
        child: Default::default(),
    };
    let workers = [
        worker("redone", HarnessId::Claude),
        worker("quiet", HarnessId::Claude),
        worker("checked", HarnessId::Claude),
        worker("ask", HarnessId::Claude),
        worker("busy", HarnessId::Opencode),
    ]
    .map(Listed::Worker);
    let seen = HashMap::from([
        (
            WorkerId::parse("redone").unwrap(),
            ReportKind::parse("done").unwrap(),
        ),
        (
            WorkerId::parse("quiet").unwrap(),
            ReportKind::parse("done").unwrap(),
        ),
        (
            WorkerId::parse("checked").unwrap(),
            ReportKind::parse("check").unwrap(),
        ),
        (
            WorkerId::parse("ask").unwrap(),
            ReportKind::parse("question").unwrap(),
        ),
        (
            WorkerId::parse("busy").unwrap(),
            ReportKind::parse("done").unwrap(),
        ),
    ]);
    let sent: HashSet<String> = ["redone", "checked", "ask", "busy"]
        .map(String::from)
        .into();
    let active = HashSet::from([SessionId::new("ses_ralphbusy")]);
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
        kind: HarnessId::Cursor,
        child: Default::default(),
    })];
    let seen = HashMap::from([(
        WorkerId::parse("w").unwrap(),
        ReportKind::parse("question").unwrap(),
    )]);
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
    let seen = HashMap::from([(
        WorkerId::parse("w").unwrap(),
        ReportKind::parse("done").unwrap(),
    )]);
    let blocked = HashSet::from(["w".to_string()]);
    let states = worker_states(&workers, &seen, &HashSet::new(), None, &blocked);
    assert_eq!(states[0].state, RowState::Gone);
    assert!(!states[0].is_running() && !states[0].is_blocked());
}

#[test]
fn latest_states_keep_only_worker_senders() {
    let watch = crate::worker::WatchId::parse("watch:ci").unwrap();
    let reports = [
        Report::watch(&watch, chrono::DateTime::UNIX_EPOCH, "x".into()),
        Report::check(
            &NoticeSender::server(["A", "B"].map(|id| WorkerId::parse(id).unwrap()).to_vec())
                .unwrap(),
            chrono::DateTime::UNIX_EPOCH,
            "y".into(),
        ),
    ];
    let states = latest_states(&reports);
    assert_eq!(states.len(), 2);
    assert_eq!(states.get("A"), Some(&ReportKind::Check));
    assert_eq!(states.get("B"), Some(&ReportKind::Check));
}
