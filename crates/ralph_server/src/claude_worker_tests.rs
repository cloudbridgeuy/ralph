use super::*;
use crate::codex_worker::resume::Resumed;
use ralph_core::worker::{Grants, Report, ReportKind, ReportStatus, TurnEnd};
use tempfile::TempDir;

const ASK: &str = r#"{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"},"tool_use_id":"t1"}}"#;

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        locked(&self.0).extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Run {
    shared: Shared,
    sink: Sink,
    dir: TempDir,
    events: Vec<WorkerEvent>,
}

impl Run {
    fn written(&self) -> String {
        String::from_utf8(locked(&self.sink.0).clone()).unwrap()
    }

    fn reports(&self) -> Vec<Report> {
        let Ok(entries) = fs::read_dir(self.dir.path().join("inbox")) else {
            return Vec::new();
        };
        entries
            .filter_map(Result::ok)
            .filter_map(|entry| fs::read(entry.path()).ok())
            .filter_map(|bytes| serde_json::from_slice(&bytes).ok())
            .collect()
    }

    fn permission_events(&self) -> Vec<&WorkerEvent> {
        self.events
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    WorkerEvent::PermissionAsked(_) | WorkerEvent::PermissionSettled
                )
            })
            .collect()
    }
}

fn run(mode: PermissionMode, lines: &[&str]) -> Run {
    run_after(mode, |_| {}, lines)
}

fn run_after(mode: PermissionMode, setup: impl FnOnce(&mut Shared), lines: &[&str]) -> Run {
    run_with(mode, false, setup, lines)
}

fn run_with(
    mode: PermissionMode,
    scheduled: bool,
    setup: impl FnOnce(&mut Shared),
    lines: &[&str],
) -> Run {
    let dir = TempDir::new().unwrap();
    let store = dir.path();
    let sink = Sink::default();
    let events = Events::default();
    let inbox = || Inbox::new(store.join("inbox"));
    let mut shared = Shared {
        id: "w".into(),
        turns: Mutex::default(),
        stdin: Mutex::new(Some(Box::new(sink.clone()))),
        events: Arc::clone(&events),
        permissions: PermissionQueue::new("p".into(), "w".into(), inbox(), Arc::clone(&events)),
        mode,
        scheduled,
        store: store.to_path_buf(),
        heartbeat: Heartbeat::new(store.join("activity"), store.join("gone")),
        markers: WorkerMarkers::new(store, "w"),
        inbox: inbox(),
        closing: AtomicBool::new(false),
        exited: AtomicBool::new(false),
        finished: AtomicBool::new(false),
        results: store.join("interrupt-result"),
        expected_session: None,
        turn_seq: AtomicU64::new(0),
        usage: None,
        changes: None,
    };
    setup(&mut shared);
    let (tx, rx) = mpsc::channel();
    for line in lines {
        tx.send((*line).to_string()).unwrap();
    }
    drop(tx);
    let (ready, _) = mpsc::channel();
    shared.read(rx, Some(ready));
    let events = locked(&events).clone();
    Run {
        shared,
        sink,
        dir,
        events,
    }
}

#[test]
fn a_permission_line_without_a_request_id_posts_one_failure_and_queues_nothing() {
    let line = ASK.replace(r#""request_id":"r1","#, "");
    let run = run(PermissionMode::Ask, &[&line]);
    assert!(run.permission_events().is_empty());
    let reports = run.reports();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].status.as_str(), "blocked");
    assert_eq!(
        reports[0].text,
        "claude sent a permission request ralph can't answer (no request_id or no input object); the worker is stuck — close it."
    );
}

#[test]
fn yolo_never_queues_or_publishes() {
    let run = run(PermissionMode::Yolo, &[ASK]);
    assert!(run.permission_events().is_empty());
    assert!(run.reports().is_empty());
}

fn mcptools_ask(id: &str, input: &str) -> String {
    format!(
        r#"{{"type":"control_request","request_id":"{id}","request":{{"subtype":"can_use_tool","tool_name":"mcp__mcptools__execute","input":{input},"tool_use_id":"t1"}}}}"#
    )
}

#[test]
fn an_elevated_mcptools_call_waits_for_the_person_in_ask_and_is_allowed_in_yolo() {
    let ask = mcptools_ask("w1", r#"{"allowWrites":true}"#);
    let asked = run(PermissionMode::Ask, &[&ask]);
    assert!(matches!(
        asked.permission_events().as_slice(),
        [WorkerEvent::PermissionAsked(content)] if content.tool == "mcp__mcptools__execute"
    ));
    assert_eq!(asked.written(), "");
    let yolo = run(PermissionMode::Yolo, &[&ask]);
    assert!(yolo.permission_events().is_empty());
    assert!(
        yolo.written().contains(r#""behavior":"allow""#),
        "{}",
        yolo.written()
    );
}

#[test]
fn a_read_mcptools_call_is_allowed_without_asking_in_both_modes() {
    for mode in [PermissionMode::Yolo, PermissionMode::Ask] {
        let run = run(mode, &[&mcptools_ask("r1", r#"{"code":"return 1;"}"#)]);
        assert!(run.permission_events().is_empty());
        assert!(
            run.written().contains(r#""behavior":"allow""#),
            "{}",
            run.written()
        );
    }
}

#[test]
fn a_scheduled_worker_denies_and_reports_in_both_modes_and_never_queues() {
    for mode in [PermissionMode::Yolo, PermissionMode::Ask] {
        let ask = mcptools_ask("w1", r#"{"allowWrites":true}"#);
        let run = run_with(mode, true, |_| {}, &[&ask]);
        assert!(run.permission_events().is_empty());
        assert!(
            run.written().contains(r#""behavior":"deny""#),
            "{}",
            run.written()
        );
        let reports = run.reports();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].from.to_string(), "w");
        assert_eq!(reports[0].status, ReportKind::Worker(ReportStatus::Blocked));
        assert!(reports[0].text.contains("mcp__mcptools__execute"));
    }
}

#[test]
fn a_scheduled_worker_reads_through_mcptools_without_a_report() {
    let ask = mcptools_ask("r1", r#"{"code":"return 1;"}"#);
    let run = run_with(PermissionMode::Ask, true, |_| {}, &[&ask]);
    assert!(run.written().contains(r#""behavior":"allow""#));
    assert!(run.reports().is_empty());
}

#[test]
fn a_cancel_settles_by_the_raw_id_after_the_queue_published_the_prefixed_id() {
    let cancel = r#"{"type":"control_cancel_request","request_id":"r1"}"#;
    let run = run(PermissionMode::Ask, &[ASK, cancel]);
    let asked = run.permission_events();
    assert!(matches!(
        asked.as_slice(),
        [WorkerEvent::PermissionAsked(content), WorkerEvent::PermissionSettled]
            if content.request_id == "p.r1"
    ));
    let stale = run
        .shared
        .permissions
        .take_answer("p.r1", "allow_once")
        .err()
        .unwrap();
    assert!(stale.starts_with("stale request"));
}

#[test]
fn the_session_record_holds_the_session_id_and_spawn_settings() {
    let request = SpawnRequest {
        worktree: "/w".into(),
        exe: "/ralph".into(),
        inbox: "/store/inbox".into(),
        task: "t".into(),
        at: 1,
        snapshots: false,
        model: Some("haiku".into()),
        scheduled: false,
    };
    let record = session_record("sid", &request, Path::new("/store"), PermissionMode::Yolo);
    assert_eq!(record.session_id, "sid");
    assert_eq!(record.cwd, PathBuf::from("/w"));
    assert_eq!(record.store, Some(PathBuf::from("/store")));
    assert_eq!(record.model.as_deref(), Some("haiku"));
    assert_eq!(record.permissions, Some(PermissionMode::Yolo));
    assert!(!record.scheduled);
    let scheduled = SpawnRequest {
        scheduled: true,
        ..request
    };
    let record = session_record("sid", &scheduled, Path::new("/store"), PermissionMode::Yolo);
    assert!(record.scheduled);
}

fn spawn_request() -> SpawnRequest {
    SpawnRequest {
        worktree: "/w".into(),
        exe: "/ralph".into(),
        inbox: "/store/inbox".into(),
        task: "t".into(),
        at: 1,
        snapshots: false,
        model: None,
        scheduled: false,
    }
}

fn start_files(dir: &TempDir) -> (HandoffFiles, SessionRecord) {
    let files = HandoffFiles::claude(dir.path(), "w");
    let record = session_record("sid", &spawn_request(), dir.path(), PermissionMode::Ask);
    (files, record)
}

fn paths<'a>(files: &'a HandoffFiles, config: &'a Path) -> StartPaths<'a> {
    StartPaths { files, config }
}

#[test]
fn an_interrupt_denies_each_queued_permission_before_the_interrupt_line() {
    let second = ASK.replace(r#""request_id":"r1""#, r#""request_id":"r2""#);
    let run = run(PermissionMode::Ask, &[ASK, &second]);
    let lines = run.shared.interrupt_sends("turn-4");
    assert_eq!(
        lines,
        interrupt_lines(&["r1".into(), "r2".into()], "turn-4")
    );
    assert_eq!(lines.len(), 3);
    assert!(lines[0].contains(r#""behavior":"deny""#));
    assert!(lines[2].contains("interrupt-turn-4"));
    assert!(run.shared.permissions.take_answer("p.r1", "deny").is_err());
}

#[test]
fn a_new_session_writes_the_owner_and_the_record_before_turn_one() {
    let dir = TempDir::new().unwrap();
    let (files, record) = start_files(&dir);
    let config = worker_config_path(dir.path(), "w");
    let steps = start_steps(&ClaudeSession::New("sid"));
    write_start_files(
        steps,
        &paths(&files, &config),
        &record,
        std::process::id(),
        None,
    )
    .unwrap();
    assert!(files.owner.exists());
    assert_eq!(fs::read_to_string(&files.session).unwrap(), record.render());
}

#[test]
fn a_resume_writes_the_owner_and_leaves_the_record_alone() {
    let dir = TempDir::new().unwrap();
    let (files, record) = start_files(&dir);
    let config = worker_config_path(dir.path(), "w");
    let steps = start_steps(&ClaudeSession::Resume("sid"));
    write_start_files(
        steps,
        &paths(&files, &config),
        &record,
        std::process::id(),
        None,
    )
    .unwrap();
    assert!(files.owner.exists());
    assert!(!files.session.exists());
}

#[test]
fn a_failed_record_write_removes_the_owner_file_and_reports_the_error() {
    let dir = TempDir::new().unwrap();
    let (files, record) = start_files(&dir);
    let config = worker_config_path(dir.path(), "w");
    fs::write(dir.path().join(CLAUDE_SESSION_DIR), "").unwrap();
    let steps = start_steps(&ClaudeSession::New("sid"));
    let error = write_start_files(
        steps,
        &paths(&files, &config),
        &record,
        std::process::id(),
        None,
    )
    .unwrap_err();
    assert!(error.starts_with("could not write the session record"));
    assert!(!files.owner.exists());
    assert!(!files.session.exists());
}

#[test]
fn a_failed_spawn_removes_only_the_worker_config() {
    let dir = TempDir::new().unwrap();
    let (files, _) = start_files(&dir);
    let config = worker_config_path(dir.path(), "w");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&config, "{}").unwrap();
    remove_leftovers(
        cleanup(StartFault::SpawnFailed),
        &paths(&files, &config),
        None,
    );
    assert!(!config.exists());
}

#[test]
fn init_failure_and_not_adopted_remove_the_owner_the_record_and_the_config() {
    for fault in [StartFault::InitFailed, StartFault::NotAdopted] {
        let dir = TempDir::new().unwrap();
        let (files, record) = start_files(&dir);
        let config = worker_config_path(dir.path(), "w");
        let steps = start_steps(&ClaudeSession::New("sid"));
        write_start_files(
            steps,
            &paths(&files, &config),
            &record,
            std::process::id(),
            None,
        )
        .unwrap();
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(&config, "{}").unwrap();
        remove_leftovers(cleanup(fault), &paths(&files, &config), None);
        assert!(!files.owner.exists());
        assert!(!files.session.exists());
        assert!(!config.exists());
    }
}

fn ask_from(line: &str) -> ClaudePermission {
    let ClaudeLine::Permission(ask) = decode_line(line) else {
        panic!("not a permission line");
    };
    ask
}

#[test]
fn a_permission_that_arrives_after_the_interrupt_drain_is_not_queued() {
    let run = run(PermissionMode::Ask, &[]);
    run.shared.interrupt_sends("turn-4");
    run.shared.ask(ask_from(ASK));
    let stale = run
        .shared
        .permissions
        .take_answer("p.r1", "deny")
        .err()
        .unwrap();
    assert!(stale.starts_with("stale request"), "{stale}");
}

fn end_turn(run: &Run) {
    run.shared.perform(vec![Action::Emit(WorkerEvent::TurnEnded(
        ralph_core::worker::TurnEnd::Succeeded,
    ))]);
}

#[test]
fn a_refused_permission_writes_a_deny_line() {
    let run = run(PermissionMode::Ask, &[]);
    run.shared.interrupt_sends("turn-4");
    run.shared.ask(ask_from(ASK));
    assert_eq!(run.written(), format!("{}\n", deny_line("r1")));
}

#[test]
fn a_turn_end_clears_the_refusal() {
    let run = run(PermissionMode::Ask, &[]);
    run.shared.interrupt_sends("turn-4");
    end_turn(&run);
    run.shared.ask(ask_from(ASK));
    assert!(run.written().is_empty());
    assert!(run
        .shared
        .permissions
        .take_answer("p.r1", "allow_once")
        .is_ok());
}

#[test]
fn an_interrupt_after_the_turn_end_clear_keeps_the_refusal() {
    let run = run(PermissionMode::Ask, &[]);
    end_turn(&run);
    run.shared.interrupt_sends("turn-5");
    run.shared.ask(ask_from(ASK));
    assert_eq!(run.written(), format!("{}\n", deny_line("r1")));
    assert!(run.shared.permissions.take_answer("p.r1", "deny").is_err());
}

#[test]
fn an_interrupt_pending_when_claude_exits_writes_gone() {
    let run = run_after(
        PermissionMode::Ask,
        |shared| {
            shared.accept("task".into());
            shared.interrupt("stop".into(), "e1".into());
        },
        &[],
    );
    let result = fs::read_to_string(run.dir.path().join("interrupt-result").join("e1"));
    assert_eq!(result.ok().as_deref(), Some("gone"));
}

#[test]
fn an_interrupt_for_a_worker_without_a_process_writes_gone() {
    let dir = TempDir::new().unwrap();
    let host = ClaudeHost::new(dir.path().to_path_buf());
    let files = host.files("w");
    write_file(&files.interrupt.join("e1"), "stop").unwrap();
    host.poll();
    assert!(!files.interrupt.join("e1").exists());
    assert_eq!(
        fs::read_to_string(files.interrupt_result.join("e1"))
            .ok()
            .as_deref(),
        Some("gone")
    );
}

const TRANSCRIPT_LINE: &str = r#"{"type":"assistant","message":{"id":"msg_011CggUooV9a78WEoGFHAqhN","model":"claude-haiku-5-5","stop_reason":"end_turn","usage":{"input_tokens":2,"cache_creation_input_tokens":5149,"cache_read_input_tokens":2810,"output_tokens":1371,"output_tokens_details":{"thinking_tokens":1168},"server_tool_use":{"web_search_requests":0,"web_fetch_requests":0},"service_tier":"standard","cache_creation":{"ephemeral_1h_input_tokens":5149,"ephemeral_5m_input_tokens":0},"inference_geo":"global","iterations":[{"input_tokens":2,"output_tokens":1371,"cache_read_input_tokens":2810,"cache_creation_input_tokens":5149,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":5149},"type":"message"}],"speed":"standard","fallback_credit":null}}}"#;

fn with_usage(run: &mut Run) -> PathBuf {
    let store = run.dir.path();
    let transcript = store.join("s1.jsonl");
    fs::write(&transcript, TRANSCRIPT_LINE).unwrap();
    run.shared.usage = Some(HeadlessUsage {
        target: UsageTarget {
            worker: "w".into(),
            seen: store.join("w.usage-seen"),
            store: Some(store.to_path_buf()),
            usage: store.join("usage.jsonl"),
        },
        session_id: "s1".into(),
        transcript,
        finished: Mutex::default(),
    });
    store.join("usage.jsonl")
}

fn rows(usage: &Path) -> Vec<Value> {
    fs::read_to_string(usage)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn a_turn_end_records_the_transcript_as_one_claude_row() {
    let mut run = run(PermissionMode::Ask, &[]);
    let usage = with_usage(&mut run);
    end_turn(&run);
    end_turn(&run);
    let rows = rows(&usage);
    assert_eq!(rows.len(), 1, "{rows:?}");
    let row = &rows[0];
    assert_eq!(row["kind"], "worker");
    assert_eq!(row["worker_id"], "w");
    assert_eq!(row["harness"], "claude");
    assert_eq!(row["model"], "claude-haiku-5-5");
    assert_eq!(row["session_id"], "s1");
    assert_eq!(row["input_tokens"], 2);
    assert_eq!(row["cache_read_input_tokens"], 2810);
    assert_eq!(row["cache_creation_input_tokens"], 5149);
    assert_eq!(row["cache_write_1h"], 5149);
    assert_eq!(row["output_tokens"], 1371);
    assert_eq!(row["reasoning_tokens"], 1168);
    assert!(row["cost_usd"].is_null());
    assert!(row["turn_id"].is_null());
    assert!(row.get("cost_source").is_none());
}

#[test]
fn a_headless_claude_row_carries_the_ticket_of_its_spawn_record() {
    let mut run = run(PermissionMode::Ask, &[]);
    let usage = with_usage(&mut run);
    crate::ledger::fixtures::spawn_record(run.dir.path(), "w", "GUZ-9");
    end_turn(&run);
    let rows = rows(&usage);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["harness"], "claude");
    assert_eq!(rows[0]["ticket"], "GUZ-9");
}

#[test]
fn claude_exit_records_the_rows_not_yet_seen() {
    let mut run = run(PermissionMode::Ask, &[]);
    let usage = with_usage(&mut run);
    run.shared.finished = AtomicBool::default();
    let (lines, rx) = mpsc::channel::<String>();
    drop(lines);
    run.shared.read(rx, None);
    assert_eq!(rows(&usage).len(), 1);
}

#[test]
fn close_records_usage_before_it_frees_the_owner_file() {
    let mut run = run(PermissionMode::Ask, &[]);
    let usage = with_usage(&mut run);
    // The owner file doubles as the transcript: freeing the owner first
    // would leave nothing to record, so a row proves the order.
    let owner = run.shared.usage.as_ref().unwrap().transcript.clone();
    release_owner(&run.shared, &owner);
    assert!(!owner.exists());
    assert_eq!(rows(&usage).len(), 1);
}

#[test]
fn a_record_after_close_writes_no_rows_even_without_the_seen_file() {
    let mut run = run(PermissionMode::Ask, &[]);
    let usage = with_usage(&mut run);
    let owner = run.dir.path().join("owner");
    fs::write(&owner, "").unwrap();
    release_owner(&run.shared, &owner);
    fs::remove_file(run.dir.path().join("w.usage-seen")).unwrap();
    run.shared.record_usage();
    assert_eq!(rows(&usage).len(), 1);
}

#[test]
fn a_turn_end_leaves_close_free_to_record_later_messages() {
    let mut run = run(PermissionMode::Ask, &[]);
    let usage = with_usage(&mut run);
    end_turn(&run);
    let transcript = run.shared.usage.as_ref().unwrap().transcript.clone();
    let second = TRANSCRIPT_LINE.replace("msg_011CggUooV9a78WEoGFHAqhN", "msg_2");
    fs::write(&transcript, format!("{TRANSCRIPT_LINE}\n{second}")).unwrap();
    let owner = run.dir.path().join("owner");
    fs::write(&owner, "").unwrap();
    release_owner(&run.shared, &owner);
    assert_eq!(rows(&usage).len(), 2);
}

const SELF_STARTED_RESULT: &str = r#"{"type":"result","subtype":"success","is_error":false,"session_id":"s1","stop_reason":"end_turn","terminal_reason":"completed","origin":{"kind":"task-notification","producer":"session-task"},"result":"Done","result_index":1}"#;
const SELF_STARTED_FAILURE: &str = r#"{"type":"result","subtype":"success","is_error":true,"session_id":"s1","origin":{"kind":"task-notification","producer":"session-task"},"result":"API Error: 500","result_index":1}"#;

fn live_run() -> Run {
    let mut run = run(PermissionMode::Ask, &[]);
    run.shared.turns = Mutex::default();
    run.shared.finished = AtomicBool::default();
    run
}

fn signal_line(run: &Run, line: &str) {
    let ClaudeLine::Signal(signal) = decode_line(line) else {
        panic!("not a signal: {line}");
    };
    run.shared.signal(signal);
}

fn finish_prompted_turn(run: &Run) {
    run.shared.accept("task".into());
    run.shared.signal(ThreadSignal::Reported);
    signal_line(
        run,
        r#"{"type":"result","subtype":"success","is_error":false}"#,
    );
}

fn activity(run: &Run) -> Option<ActivityState> {
    let text = fs::read_to_string(run.dir.path().join("activity")).ok()?;
    ralph_core::worker::ActivityMark::parse(&text).map(|mark| mark.state)
}

#[test]
fn a_turn_claude_started_itself_is_recorded_when_it_ends() {
    let mut run = live_run();
    let usage = with_usage(&mut run);
    finish_prompted_turn(&run);
    assert_eq!(rows(&usage).len(), 1);
    let written = run.written();
    let second = TRANSCRIPT_LINE.replace("msg_011CggUooV9a78WEoGFHAqhN", "msg_2");
    fs::write(
        run.dir.path().join("s1.jsonl"),
        format!("{TRANSCRIPT_LINE}\n{second}"),
    )
    .unwrap();
    signal_line(&run, SELF_STARTED_RESULT);
    assert_eq!(rows(&usage).len(), 2);
    assert_eq!(run.written(), written);
    assert!(run.reports().is_empty());
    assert!(!run.shared.markers.unreported.exists());
    assert!(!run.shared.markers.waiting.exists());
    let owner = run.dir.path().join("owner");
    fs::write(&owner, "").unwrap();
    release_owner(&run.shared, &owner);
    assert_eq!(rows(&usage).len(), 2);
}

#[test]
fn a_failed_self_started_turn_after_working_posts_one_failure_report() {
    let run = live_run();
    finish_prompted_turn(&run);
    write_file(&run.shared.markers.working, "").unwrap();
    signal_line(&run, SELF_STARTED_FAILURE);
    let reports = run.reports();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].status.as_str(), "blocked");
    assert!(
        reports[0].text.contains("API Error: 500"),
        "{}",
        reports[0].text
    );
    assert_eq!(activity(&run), Some(ActivityState::Failed));
}

#[test]
fn a_failed_self_started_turn_after_done_only_shows_failed() {
    let run = live_run();
    finish_prompted_turn(&run);
    write_file(&run.shared.markers.reported, "").unwrap();
    signal_line(&run, SELF_STARTED_FAILURE);
    assert_eq!(activity(&run), Some(ActivityState::Failed));
    assert!(run.reports().is_empty());
}

#[test]
fn an_init_with_no_prompt_in_flight_shows_the_worker_running() {
    let init = r#"{"type":"system","subtype":"init","session_id":"s1","mcp_servers":[{"name":"ralph-worker","status":"connected"}]}"#;
    let run = live_run();
    finish_prompted_turn(&run);
    let mut seen = vec![activity(&run)];
    std::thread::scope(|scope| {
        let (lines, rx) = mpsc::sync_channel(0);
        scope.spawn(|| run.shared.read(rx, None));
        for line in [init, SELF_STARTED_RESULT] {
            lines.send(line.to_string()).unwrap();
            lines.send("-".to_string()).unwrap();
            seen.push(activity(&run));
        }
    });
    assert_eq!(
        seen,
        [
            Some(ActivityState::Idle),
            Some(ActivityState::Running),
            Some(ActivityState::Idle)
        ]
    );
    let events = locked(&run.shared.events);
    let starts = events
        .iter()
        .filter(|event| matches!(event, WorkerEvent::TurnStarted));
    assert_eq!(starts.count(), 1);
    assert!(run.reports().is_empty());
}

#[test]
fn a_prompt_with_no_owner_leaves_a_lost_marker() {
    let dir = TempDir::new().unwrap();
    let host = ClaudeHost::new(dir.path().to_path_buf());
    let files = host.files("w");
    write_file(&files.prompt.join("e1"), "hello").unwrap();
    host.poll();
    assert!(!files.prompt.join("e1").exists());
    assert!(files
        .prompt
        .join(ralph_core::worker::lost_marker_name("e1"))
        .exists());
}

#[test]
fn a_prompt_this_chat_owns_but_has_not_adopted_stays_queued() {
    let dir = TempDir::new().unwrap();
    let host = ClaudeHost::new(dir.path().to_path_buf());
    let files = host.files("w");
    crate::cursor_owner::claim_owner(&files.owner).unwrap();
    write_file(&files.prompt.join("e1"), "hello").unwrap();
    host.poll();
    assert!(files.prompt.join("e1").exists());
    assert!(!files
        .prompt
        .join(ralph_core::worker::lost_marker_name("e1"))
        .exists());
}

#[test]
fn allow_always_allows_and_saves_the_classes_while_deny_saves_nothing() {
    let ask = mcptools_ask("w1", r#"{"allowWrites":true}"#);
    let denied = run(PermissionMode::Ask, &[&ask]);
    denied
        .shared
        .answer(r#"{"request_id":"p.w1","option_id":"deny"}"#)
        .unwrap();
    assert_eq!(saved_grants(denied.dir.path()), Grants::default());
    let always = run(PermissionMode::Ask, &[&ask]);
    always
        .shared
        .answer(r#"{"request_id":"p.w1","option_id":"allow_always"}"#)
        .unwrap();
    assert!(always.written().contains(r#""behavior":"allow""#));
    assert_eq!(
        saved_grants(always.dir.path()),
        Grants {
            writes: true,
            spend: false
        }
    );
}

#[test]
fn a_resume_launches_in_the_record_worktree() {
    let store = TempDir::new().unwrap();
    let worktree = TempDir::new().unwrap();
    let files = HandoffFiles::claude(store.path(), "w");
    let request = SpawnRequest {
        worktree: worktree.path().to_path_buf(),
        ..spawn_request()
    };
    let record = session_record("sid", &request, store.path(), PermissionMode::Ask);
    for path in [&files.session, &files.owner] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
    }
    fs::write(&files.session, record.render()).unwrap();
    let resumed = Resumed {
        agent: "claude",
        id: "w",
        store: store.path(),
        files: &files,
    };
    let (record, request) = resumed
        .launch(|record, request| Ok::<_, String>((record, request)))
        .unwrap();
    assert_eq!(request.worktree, worktree.path());
    assert_eq!(record.session_id, "sid");
}

const CLAUDE_STUB: &str = "#!/bin/sh\nD=\"$(dirname \"$0\")\"\nsed -n 1,6p \"$D/claude.jsonl\"\necho -\nsed -n 7,8p \"$D/claude.jsonl\"\necho -\n";

#[test]
fn claude_stub_on_the_child_path_drives_the_tool_mark() {
    use std::io::BufRead;
    let fixture = include_str!("../../core/src/worker/headless/tools/fixtures/claude.jsonl");
    let mut run = run(PermissionMode::Ask, &[]);
    let store = run.dir.path().to_path_buf();
    let markers = WorkerMarkers::new(&store, "w");
    run.shared.heartbeat = Heartbeat::new(markers.activity, markers.gone);
    let path = crate::workers::headless::install_stub(&store, CLAUDE_COMMAND, CLAUDE_STUB, fixture);
    let mut stub = Command::new(CLAUDE_COMMAND)
        .env("PATH", path)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = std::io::BufReader::new(stub.stdout.take().unwrap());
    let open_tool = || {
        let text = fs::read_to_string(&markers.tool).ok()?;
        ralph_core::worker::ToolMark::parse(&text).map(|mark| (mark.others, mark.label()))
    };
    let mut seen = Vec::new();
    std::thread::scope(|scope| {
        let (lines, rx) = mpsc::sync_channel(0);
        scope.spawn(|| run.shared.read(rx, None));
        for line in stdout.lines() {
            let line = line.unwrap();
            let barrier = line == "-";
            lines.send(line).unwrap();
            if barrier {
                seen.push(open_tool());
            }
        }
    });
    stub.wait().unwrap();
    assert_eq!(seen, [Some((1, "Bash".to_string())), None]);
}

#[test]
fn a_symlinked_worktree_reads_the_transcript_of_the_resolved_path() {
    let dir = TempDir::new().unwrap();
    let target = dir.path().join("target");
    let link = dir.path().join("link");
    fs::create_dir(&target).unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let config_dir = dir.path().join("claude");
    let mut config = AppConfig::default();
    config.claude.config_dir = Some(config_dir.clone());
    let request = SpawnRequest {
        worktree: link,
        ..spawn_request()
    };
    let usage = headless_usage("w", dir.path(), &request, &config, "sid").unwrap();
    let resolved = fs::canonicalize(&target).unwrap();
    assert_eq!(
        usage.transcript,
        claude_transcript_path(&config_dir, &resolved.to_string_lossy(), "sid")
    );
}

const RESULT: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"ok"}"#;

fn repo_request(snapshots: bool) -> (TempDir, SpawnRequest) {
    let dir = TempDir::new().unwrap();
    let worktree = dir.path().join("repo");
    let status = Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .arg(&worktree)
        .status()
        .unwrap();
    assert!(status.success());
    let request = SpawnRequest {
        worktree,
        snapshots,
        ..spawn_request()
    };
    (dir, request)
}

fn turns_after(prompt: bool, closing: bool) -> (Vec<u64>, String) {
    let (dir, request) = repo_request(true);
    let store = dir.path().join("store");
    let open = || worker_changes("w", &store, &request);
    if let Some(changes) = open() {
        changes.snapshot_turn().unwrap();
    }
    let setup = |shared: &mut Shared| {
        if prompt {
            shared.accept("task".into());
        }
        fs::write(request.worktree.join("changed.rs"), "one\n").unwrap();
        shared.closing.store(closing, Ordering::SeqCst);
    };
    let changes = open();
    run_after(
        PermissionMode::Yolo,
        |shared| {
            shared.changes = changes;
            setup(shared);
        },
        &[RESULT],
    );
    let Some(changes) = open() else {
        return (Vec::new(), String::new());
    };
    let turns = changes.turns().unwrap();
    let side = fs::read_dir(store.join("snapshots")).unwrap().next();
    let diff = Command::new("git")
        .arg("--git-dir")
        .arg(side.unwrap().unwrap().path())
        .args(["diff", "--name-only"])
        .args(["refs/ralph/workers/w/turn-0", "refs/ralph/workers/w/turn-1"])
        .output()
        .unwrap();
    (turns, String::from_utf8_lossy(&diff.stdout).into_owned())
}

#[test]
fn a_finished_turn_snapshots_only_what_the_turn_changed() {
    assert_eq!(
        turns_after(true, false),
        (vec![0, 1], "changed.rs\n".into())
    );
}

#[test]
fn a_self_started_turn_takes_a_snapshot() {
    assert_eq!(turns_after(false, false).0, [0, 1]);
}

#[test]
fn a_closing_worker_takes_no_snapshot() {
    assert_eq!(turns_after(true, true).0, [0]);
    assert_eq!(turns_after(false, true).0, [0]);
}

#[test]
fn a_spawn_with_snapshots_off_opens_no_snapshot_store() {
    let (dir, request) = repo_request(false);
    assert!(worker_changes("w", dir.path(), &request).is_none());
}

#[test]
fn a_failed_snapshot_keeps_the_turn_end() {
    let (dir, request) = repo_request(true);
    let store = dir.path().join("store");
    let changes = worker_changes("w", &store, &request);
    fs::write(&store, "not a directory").unwrap();
    let run = run_after(
        PermissionMode::Yolo,
        |shared| {
            shared.changes = changes;
            shared.accept("task".into());
        },
        &[RESULT],
    );
    assert!(run
        .events
        .contains(&WorkerEvent::TurnEnded(TurnEnd::Succeeded)));
}

#[test]
fn close_waits_for_a_snapshot_in_progress() {
    let Run { shared, dir, .. } = run(PermissionMode::Yolo, &[]);
    let shared = Arc::new(shared);
    let done = Arc::new(AtomicBool::new(false));
    let (entered_tx, entered) = mpsc::channel();
    let (busy, finishing) = (Arc::clone(&shared), Arc::clone(&done));
    let turn = thread::spawn(move || {
        busy.drive(|_| {
            entered_tx.send(()).unwrap();
            thread::sleep(SHUTDOWN_GRACE);
            finishing.store(true, Ordering::SeqCst);
            Vec::new()
        })
    });
    entered.recv().unwrap();
    let mut worker = ClaudeWorker {
        child: Command::new("true").spawn().unwrap(),
        shared,
        finished: mpsc::channel().1,
        owner: dir.path().join("owner"),
        state: HeadlessState::default(),
        session: String::new(),
        exit: ChildWatch::default(),
        deadline: None,
    };
    worker.terminate();
    assert!(done.load(Ordering::SeqCst), "close overtook the snapshot");
    turn.join().unwrap();
}
