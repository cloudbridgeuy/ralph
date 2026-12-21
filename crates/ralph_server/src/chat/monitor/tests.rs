use super::{Monitor, RefreshScope};
use crate::chat::check::CheckState;
use crate::chat::schedule_worker::tests::monitor;
use crate::cursor_owner::{now_secs, write_owner_record};
use crate::subprocess::probe_agent;
use crate::workers::headless::Heartbeat;
use crate::workers::observe_exit;
use ralph_core::chat_status::WorkerActivity;
use ralph_core::chat_status::{parsed_workers, Listed, RunningWorker};
use ralph_core::worker::{
    activity_path, agent_pid_path, blocked_path, gone_path, ready_path, sent_path, tool_path,
    working_path, ChildState, ExitMark, HandoffFiles, HarnessId, Notice, Report, ReportKind, Scope,
    WorkerId, CODEX_OWNER_DIR, INBOX_DIR, UNMARKED_EXIT_GRACE,
};
use ralph_core::workers_view::RowState;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

const NOTICE: &str = "worker agent connection ended: process exited without an exit mark";

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn worker(child: ChildState) -> RunningWorker {
    RunningWorker {
        child,
        ..RunningWorker::headless(WorkerId::parse("A").unwrap(), HarnessId::Codex)
    }
}

fn a_only() -> BTreeSet<WorkerId> {
    BTreeSet::from([WorkerId::parse("A").unwrap()])
}

fn tick(monitor: &Monitor, child: ChildState, now: Instant) {
    monitor.check_workers(vec![worker(child)], now);
}

fn posted(monitor: &Monitor) -> Vec<String> {
    let reports = monitor.inbox.peek().unwrap();
    reports.into_iter().map(|report| report.text).collect()
}

#[test]
fn failed_worker_check_does_not_queue_a_continue() {
    for report_before_check in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let files = HandoffFiles::codex(store, "A");
        write_owner_record(&files.owner, std::process::id(), "codex").unwrap();
        fs::create_dir_all(&files.prompt).unwrap();
        let monitor = checking_monitor(store);
        let sent = sent_path(store, "A");
        write(&sent, "");
        fs::File::options()
            .write(true)
            .open(sent)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1))
            .unwrap();
        write(
            &activity_path(store, "A"),
            &format!("{} failed", now_secs()),
        );
        let report = Report::ralph_blocked(
            &worker(ChildState::Alive).id,
            chrono::Utc::now(),
            "API error".to_string(),
        );
        if report_before_check {
            monitor.inbox.post(&report, 0).unwrap();
        }
        monitor.check();
        assert_eq!(fs::read_dir(&files.prompt).unwrap().count(), 0);
        assert!(!store.join("auto-continued/A").exists());

        if !report_before_check {
            monitor.inbox.post(&report, 0).unwrap();
        }
        monitor.refresh(RefreshScope::Fast);
        monitor.check();
        assert_eq!(monitor.status().unread, 1);
        assert_eq!(posted(&monitor), ["API error"]);
        assert_eq!(fs::read_dir(&files.prompt).unwrap().count(), 0);
    }
}

#[test]
fn check_posts_no_quiet_report_for_a_dead_agent_without_a_gone_mark() {
    let dir = tempfile::tempdir().unwrap();
    write(&activity_path(dir.path(), "A"), "1 running");
    write(
        &dir.path().join(CODEX_OWNER_DIR).join("A"),
        r#"{"chat_pid":1,"chat_start":"x","group":2147483646,"group_start":"y"}"#,
    );
    let mut entry = Listed::headless("A", HarnessId::Codex);
    observe_exit(dir.path(), &mut entry, probe_agent);
    let monitor = monitor(dir.path());
    monitor.check_workers(parsed_workers(vec![entry]), Instant::now());
    assert_eq!(posted(&monitor), Vec::<String>::new());
}

#[test]
fn a_dead_recorded_pid_posts_the_notice_after_the_grace() {
    for harness in [HarnessId::Cursor, HarnessId::Opencode] {
        let dir = tempfile::tempdir().unwrap();
        write(&activity_path(dir.path(), "A"), "1 running");
        write(&agent_pid_path(dir.path(), "A"), "2147483646");
        let mut entry = Listed::headless("A", harness);
        observe_exit(dir.path(), &mut entry, probe_agent);
        let running = parsed_workers(vec![entry]);
        let monitor = monitor(dir.path());
        let start = Instant::now();
        monitor.check_workers(running.clone(), start);
        monitor.check_workers(running, start + UNMARKED_EXIT_GRACE);
        assert_eq!(posted(&monitor), [NOTICE], "{harness:?}");
    }
}

#[test]
fn an_unmarked_exit_waits_out_the_grace() {
    let dir = tempfile::tempdir().unwrap();
    write(&activity_path(dir.path(), "A"), "1 running");
    let monitor = monitor(dir.path());
    let start = Instant::now();
    tick(&monitor, ChildState::Exited, start);
    let almost = start + UNMARKED_EXIT_GRACE - Duration::from_millis(1);
    tick(&monitor, ChildState::Exited, almost);
    assert_eq!(posted(&monitor), Vec::<String>::new());
    tick(&monitor, ChildState::Exited, start + UNMARKED_EXIT_GRACE);
    assert_eq!(posted(&monitor), [NOTICE]);
}

#[test]
fn an_unmarked_exit_alerts_dead_once() {
    let dir = tempfile::tempdir().unwrap();
    write(&activity_path(dir.path(), "A"), "1 running");
    let monitor = monitor(dir.path());
    let start = Instant::now();
    for graces in 0..4 {
        tick(
            &monitor,
            ChildState::Exited,
            start + UNMARKED_EXIT_GRACE * graces,
        );
    }
    assert_eq!(posted(&monitor), [NOTICE]);
    assert!(!gone_path(dir.path(), "A").exists());
}

#[test]
fn a_late_mark_posts_no_second_notice() {
    let dir = tempfile::tempdir().unwrap();
    write(&activity_path(dir.path(), "A"), "1 running");
    let monitor = monitor(dir.path());
    let start = Instant::now();
    tick(&monitor, ChildState::Exited, start);
    tick(&monitor, ChildState::Exited, start + UNMARKED_EXIT_GRACE);
    write(&gone_path(dir.path(), "A"), "agent exited");
    tick(
        &monitor,
        ChildState::Exited,
        start + UNMARKED_EXIT_GRACE * 2,
    );
    assert_eq!(posted(&monitor), [NOTICE]);
    assert_eq!(monitor.posted_unmarked_exits(), a_only());
}

#[test]
fn a_revived_worker_forgets_its_unmarked_exit() {
    let dir = tempfile::tempdir().unwrap();
    write(&activity_path(dir.path(), "A"), "1 idle");
    let monitor = monitor(dir.path());
    let start = Instant::now();
    tick(&monitor, ChildState::Exited, start);
    tick(&monitor, ChildState::Exited, start + UNMARKED_EXIT_GRACE);
    assert_eq!(monitor.posted_unmarked_exits(), a_only());
    tick(&monitor, ChildState::Alive, start + UNMARKED_EXIT_GRACE * 2);
    assert!(monitor.posted_unmarked_exits().is_empty());
    let again = start + UNMARKED_EXIT_GRACE * 3;
    tick(&monitor, ChildState::Exited, again);
    assert_eq!(posted(&monitor), [NOTICE]);
    tick(&monitor, ChildState::Exited, again + UNMARKED_EXIT_GRACE);
    assert_eq!(posted(&monitor), [NOTICE, NOTICE]);
}

fn checking_monitor(dir: &Path) -> Monitor {
    write(&activity_path(dir, "A"), "1 running");
    Monitor {
        worker_check_secs: Some(60),
        ..monitor(dir)
    }
}

fn refreshed(monitor: &Monitor, child: ChildState, now: Instant) {
    monitor.post_unmarked_exits(&[worker(child)], now);
}

#[test]
fn an_unmarked_exit_posts_after_the_grace_without_a_check_tick() {
    let dir = tempfile::tempdir().unwrap();
    let monitor = checking_monitor(dir.path());
    let start = Instant::now();
    refreshed(&monitor, ChildState::Exited, start);
    let almost = start + UNMARKED_EXIT_GRACE - Duration::from_millis(1);
    refreshed(&monitor, ChildState::Exited, almost);
    assert_eq!(posted(&monitor), Vec::<String>::new());
    refreshed(&monitor, ChildState::Exited, start + UNMARKED_EXIT_GRACE);
    assert_eq!(posted(&monitor), [NOTICE]);
    assert_eq!(monitor.posted_unmarked_exits(), a_only());
}

#[test]
fn checks_off_posts_no_unmarked_notice() {
    let dir = tempfile::tempdir().unwrap();
    let monitor = Monitor {
        worker_check_secs: None,
        ..checking_monitor(dir.path())
    };
    let start = Instant::now();
    refreshed(&monitor, ChildState::Exited, start);
    refreshed(&monitor, ChildState::Exited, start + UNMARKED_EXIT_GRACE);
    assert_eq!(posted(&monitor), Vec::<String>::new());
}

#[test]
fn refresh_and_check_post_one_notice_between_them() {
    let dir = tempfile::tempdir().unwrap();
    let monitor = checking_monitor(dir.path());
    let start = Instant::now();
    tick(&monitor, ChildState::Exited, start);
    refreshed(&monitor, ChildState::Exited, start + UNMARKED_EXIT_GRACE);
    assert_eq!(posted(&monitor), [NOTICE]);
    tick(
        &monitor,
        ChildState::Exited,
        start + UNMARKED_EXIT_GRACE * 2,
    );
    refreshed(
        &monitor,
        ChildState::Exited,
        start + UNMARKED_EXIT_GRACE * 3,
    );
    assert_eq!(posted(&monitor), [NOTICE]);
}

#[test]
fn a_refresh_forgets_the_exit_of_a_worker_alive_again_or_unlisted() {
    let dir = tempfile::tempdir().unwrap();
    let monitor = checking_monitor(dir.path());
    let start = Instant::now();
    let at = |halves: u32| start + UNMARKED_EXIT_GRACE / 2 * halves;
    refreshed(&monitor, ChildState::Exited, at(0));
    refreshed(&monitor, ChildState::Alive, at(1));
    refreshed(&monitor, ChildState::Exited, at(2));
    assert_eq!(posted(&monitor), Vec::<String>::new());
    refreshed(&monitor, ChildState::Exited, at(4));
    refreshed(&monitor, ChildState::Alive, at(5));
    assert!(monitor.posted_unmarked_exits().is_empty());
    refreshed(&monitor, ChildState::Exited, at(6));
    refreshed(&monitor, ChildState::Exited, at(8));
    assert_eq!(posted(&monitor), [NOTICE, NOTICE]);
    monitor.post_unmarked_exits(&[], at(9));
    assert!(monitor.posted_unmarked_exits().is_empty());
    refreshed(&monitor, ChildState::Exited, at(10));
    refreshed(&monitor, ChildState::Exited, at(12));
    assert_eq!(posted(&monitor), [NOTICE, NOTICE, NOTICE]);
}

#[test]
fn a_notice_the_inbox_refused_is_not_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let monitor = checking_monitor(dir.path());
    let inbox = dir.path().join(INBOX_DIR);
    write(&inbox, "");
    let start = Instant::now();
    refreshed(&monitor, ChildState::Exited, start);
    refreshed(&monitor, ChildState::Exited, start + UNMARKED_EXIT_GRACE);
    fs::remove_file(inbox).unwrap();
    refreshed(
        &monitor,
        ChildState::Exited,
        start + UNMARKED_EXIT_GRACE * 2,
    );
    tick(
        &monitor,
        ChildState::Exited,
        start + UNMARKED_EXIT_GRACE * 3,
    );
    assert_eq!(posted(&monitor), Vec::<String>::new());
    assert!(monitor.posted_unmarked_exits().is_empty());
}

#[test]
fn a_server_death_posts_one_notice_naming_every_worker() {
    let dir = tempfile::tempdir().unwrap();
    let workers = ["o1", "o2"].map(|id| {
        write(&activity_path(dir.path(), id), "1 idle");
        write(&gone_path(dir.path(), id), "scope server pid 7\ngone");
        RunningWorker::headless(WorkerId::parse(id).unwrap(), HarnessId::Opencode)
    });
    let monitor = checking_monitor(dir.path());
    let start = Instant::now();
    for graces in 0..3 {
        let now = start + UNMARKED_EXIT_GRACE * graces;
        monitor.check_workers(workers.to_vec(), now);
        monitor.post_unmarked_exits(&workers, now);
    }
    assert_eq!(
        posted(&monitor),
        ["opencode server pid 7 ended: gone; affected workers: o1, o2"]
    );
}

#[test]
fn a_marked_headless_exit_posts_one_notice_and_keeps_its_mark() {
    for harness in [
        HarnessId::Agy,
        HarnessId::Opencode,
        HarnessId::Cursor,
        HarnessId::Codex,
        HarnessId::Claude,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let gone = gone_path(dir.path(), "A");
        let heartbeat = Heartbeat::new(activity_path(dir.path(), "A"), gone.clone());
        heartbeat.gone(&Scope::Worker, "agent exited");
        let running = vec![RunningWorker {
            kind: harness,
            ..worker(ChildState::Exited)
        }];
        let start = Instant::now();
        for chat in [checking_monitor(dir.path()), checking_monitor(dir.path())] {
            for graces in 0..3 {
                let now = start + UNMARKED_EXIT_GRACE * graces;
                chat.post_unmarked_exits(&running, now);
                chat.check_workers(running.clone(), now);
            }
            assert_eq!(
                posted(&chat),
                ["worker agent connection ended: agent exited"],
                "{harness:?}"
            );
        }
        let mark = ExitMark::parse(&fs::read_to_string(gone).unwrap());
        assert_eq!(mark.notice, Notice::Posted, "{harness:?}");
    }
}

fn claude_worker() -> RunningWorker {
    RunningWorker {
        kind: HarnessId::Claude,
        ..worker(ChildState::Alive)
    }
}

#[test]
fn a_worker_that_leaves_the_list_leaves_no_gone_mark() {
    let dir = tempfile::tempdir().unwrap();
    write(&ready_path(dir.path(), "A"), "");
    write(&blocked_path(dir.path(), "A"), "");
    let monitor = monitor(dir.path());
    monitor.check_workers(vec![claude_worker()], Instant::now());
    monitor.check_workers(Vec::new(), Instant::now());
    assert!(!gone_path(dir.path(), "A").exists());
}

#[test]
fn a_quiet_claude_worker_posts_the_quiet_alert() {
    let dir = tempfile::tempdir().unwrap();
    write(&activity_path(dir.path(), "A"), "1 running");
    let monitor = monitor(dir.path());
    monitor.check_workers(vec![claude_worker()], Instant::now());
    let texts = posted(&monitor);
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(texts[0].starts_with("quiet "), "{texts:?}");
}

#[test]
fn a_silent_working_worker_posts_one_alert() {
    let dir = tempfile::tempdir().unwrap();
    write(&activity_path(dir.path(), "A"), "1 idle");
    write(&working_path(dir.path(), "A"), "");
    let monitor = monitor(dir.path());
    monitor.check_workers(vec![claude_worker()], Instant::now());
    monitor.check_workers(vec![claude_worker()], Instant::now());
    let texts = posted(&monitor);
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(
        texts[0].starts_with("said it is working; no activity for "),
        "{texts:?}"
    );
}

#[test]
fn a_working_marker_hides_an_older_report() {
    let dir = tempfile::tempdir().unwrap();
    let monitor = monitor(dir.path());
    let state = CheckState {
        reports: [("A".to_string(), "2026-01-01T00:00:00Z".to_string())].into(),
        ..CheckState::default()
    };
    let reported = || {
        monitor
            .observe(&state, &claude_worker())
            .reported_since_nudge
    };
    assert!(reported());
    write(&working_path(dir.path(), "A"), "");
    assert!(!reported());
}

#[test]
fn the_status_line_shows_a_working_worker_as_running_not_reported() {
    let dir = tempfile::tempdir().unwrap();
    let owner = HandoffFiles::claude(dir.path(), "A").owner;
    write_owner_record(&owner, std::process::id(), "claude").unwrap();
    let monitor = monitor(dir.path());
    let done = ReportKind::parse("done").unwrap();
    crate::watches::locked(&monitor.seen).insert(WorkerId::parse("A").unwrap(), done);
    let state = || {
        monitor.refresh(RefreshScope::Fast);
        monitor.status().workers[0].state
    };
    assert_eq!(state(), RowState::Live(WorkerActivity::Reported(done)));
    write(&working_path(dir.path(), "A"), "");
    assert_eq!(state(), RowState::Live(WorkerActivity::Running));
}

#[test]
fn a_quiet_worker_with_an_open_tool_names_the_tool() {
    let dir = tempfile::tempdir().unwrap();
    write(&activity_path(dir.path(), "A"), "1 running");
    write(&tool_path(dir.path(), "A"), "1 0 Bash\n");
    let monitor = monitor(dir.path());
    monitor.check_workers(vec![claude_worker()], Instant::now());
    let texts = posted(&monitor);
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(texts[0].starts_with("tool Bash running "), "{texts:?}");
}

#[test]
fn concurrent_refresh_after_drain_does_not_clobber_unread_back_to_stale() {
    use ralph_core::inbox::Selection;
    use ralph_core::worker::{Report, ReportStatus};
    use std::sync::{mpsc, Arc};

    let dir = tempfile::tempdir().unwrap();
    let monitor = Arc::new(monitor(dir.path()));
    let report = Report::from_worker(
        &WorkerId::parse("w1").unwrap(),
        chrono::DateTime::UNIX_EPOCH,
        ReportStatus::Done,
        "HALFWAY HOLDTURN".to_string(),
    );
    monitor.inbox.post(&report, 0).unwrap();

    let (peeked_tx, peeked_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (second_done_tx, second_done_rx) = mpsc::channel();

    let bg = Arc::clone(&monitor);
    let bg_thread = std::thread::spawn(move || {
        bg.refresh_with(RefreshScope::Fast, || {
            peeked_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        });
    });

    peeked_rx.recv().unwrap();
    let drained = monitor
        .drain(Selection::All, ralph_core::inbox_history::Fate::Sent)
        .unwrap();
    assert_eq!(drained.len(), 1);

    let fg = Arc::clone(&monitor);
    let fg_thread = std::thread::spawn(move || {
        fg.refresh(RefreshScope::Fast);
        let _ = second_done_tx.send(());
    });

    let _ = second_done_rx.recv_timeout(Duration::from_millis(150));
    release_tx.send(()).unwrap();

    bg_thread.join().unwrap();
    fg_thread.join().unwrap();
    assert_eq!(monitor.status().unread, 0);
}
