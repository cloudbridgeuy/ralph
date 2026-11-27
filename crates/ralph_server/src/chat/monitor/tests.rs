use super::Monitor;
use crate::chat::schedule_worker::tests::monitor;
use crate::subprocess::probe_agent;
use crate::workers::observe_exit;
use ralph_core::chat_status::{parsed_workers, Listed, RunningWorker};
use ralph_core::worker::{
    activity_path, agent_pid_path, gone_path, ChildState, HarnessId, WorkerId, CODEX_OWNER_DIR,
    UNMARKED_EXIT_GRACE,
};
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
