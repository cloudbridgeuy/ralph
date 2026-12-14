use crate::chat::monitor::{Monitor, POLL};
use crate::config::ScheduleSection;
use crate::cursor_owner::saved_workers;
use crate::warn::warn_if_err;
use crate::watches::locked;
use crate::workers::{exit_scope, running_workers, SpawnArgs, Workers};
use ralph_core::chat_status::{parsed_workers, RunningWorker};
use ralph_core::schedule::{Task, TaskStatus};
use ralph_core::schedule_resume::{
    finish_step, resume_failed_text, resumed_child, FinishStep, Message, FINISH_TURN_MESSAGE,
};
use ralph_core::schedule_worker::{
    begin_run, chat_report, is_still_running, is_worker_task, plan_worker_tick, start_failure_text,
    timed_out_text, vanished_text, worker_brief, worker_id, EndInput, WorkerEnd, WorkerFire,
};
use ralph_core::worker::{TargetRequest, Worker, WorkerId};
use std::path::Path;
use std::sync::{Arc, Mutex};

struct Starting(Arc<Mutex<Vec<String>>>, String);

impl Starting {
    fn enter(monitor: &Monitor, id: &str) -> Self {
        locked(&monitor.starting).push(id.to_string());
        Self(Arc::clone(&monitor.starting), id.to_string())
    }
}

fn starting_ids(monitor: &Monitor) -> Vec<String> {
    locked(&monitor.starting).clone()
}

impl Drop for Starting {
    fn drop(&mut self) {
        locked(&self.0).retain(|id| id != &self.1);
    }
}

pub fn stored_workers(store_dir: &Path) -> Vec<Worker> {
    parsed_workers(running_workers(store_dir))
        .into_iter()
        .filter(RunningWorker::is_live)
        .map(|worker| Worker::running(worker.id, worker.kind))
        .chain(saved_workers(store_dir))
        .collect()
}

pub fn tick_workers(monitor: &Monitor, starts: &mut Vec<std::thread::JoinHandle<()>>) {
    starts.retain(|start| !start.is_finished());
    let tasks = monitor.schedule.load_all();
    if !tasks.iter().any(is_worker_task) || monitor.watches.is_closing() {
        return;
    }
    let any_running = tasks
        .iter()
        .any(|task| is_worker_task(task) && task.status == TaskStatus::Running);
    let running = if any_running {
        let running = parsed_workers(running_workers(&monitor.store_dir));
        monitor
            .scheduled_reports
            .ingest(|| monitor.inbox.peek())
            .ok();
        running
    } else {
        Vec::new()
    };
    let starting = starting_workers(monitor);
    let reports = monitor.scheduled_reports.snapshot();
    let now = chrono::Utc::now();
    let input = EndInput {
        reports: &reports,
        running: &running,
        starting: &starting,
        now,
    };
    let plan = plan_worker_tick(&tasks, &input, POLL);
    for (task, end) in &plan.ended {
        end_task(monitor, task, end, now);
    }
    finish_lost_turns(monitor, &running, now);
    for fire in plan.fire {
        if let Some(start) = start_task(monitor, fire, now) {
            starts.push(start);
        }
    }
}

fn resuming_ids(monitor: &Monitor) -> Vec<String> {
    locked(&monitor.resuming)
        .iter()
        .map(|turn| turn.task.clone())
        .collect()
}

fn starting_workers(monitor: &Monitor) -> Vec<WorkerId> {
    starting_ids(monitor)
        .into_iter()
        .chain(resuming_ids(monitor))
        .filter_map(|task| WorkerId::parse(&worker_id(&task)).ok())
        .collect()
}

fn finish_lost_turns(
    monitor: &Monitor,
    running: &[RunningWorker],
    now: chrono::DateTime<chrono::Utc>,
) {
    let tasks = monitor.schedule.load_all();
    locked(&monitor.resuming).retain_mut(|turn| {
        let Some(task) = tasks
            .iter()
            .find(|task| task.id == turn.task && task.status == TaskStatus::Running)
        else {
            return false;
        };
        let worker = worker_id(&task.id);
        let exit = exit_scope(&monitor.store_dir, &worker);
        let child = resumed_child(&worker, running, exit.as_ref());
        match finish_step(turn, child, now) {
            FinishStep::Wait => return true,
            FinishStep::Send => match monitor.workers.nudge(&worker, FINISH_TURN_MESSAGE) {
                Ok(_) => {
                    turn.message = Message::Sent;
                    return true;
                }
                Err(error) => crate::warn::warn(format!("resuming worker {worker}: {error}")),
            },
            FinishStep::Fail => {}
        }
        post_report(monitor, task, resume_failed_text(turn), now);
        crate::schedule_rearm::finish_worker(
            &monitor.schedule,
            &monitor.inbox,
            task,
            &WorkerEnd::Attention,
            now,
        );
        false
    });
}

fn post_report(monitor: &Monitor, task: &Task, text: String, now: chrono::DateTime<chrono::Utc>) {
    let report = chat_report(&task.id, text, now);
    warn_if_err(
        report
            .map_err(std::io::Error::other)
            .and_then(|report| monitor.inbox.post(&report, 0)),
        format!("posting schedule {}", task.id),
    );
}

fn end_task(monitor: &Monitor, task: &Task, end: &WorkerEnd, now: chrono::DateTime<chrono::Utc>) {
    let worker = worker_id(&task.id);
    match end {
        WorkerEnd::Done => settle_done(&monitor.workers, &worker),
        WorkerEnd::Attention => {}
        WorkerEnd::TimedOut => {
            let stop_error = monitor
                .workers
                .stop_harness(&worker)
                .err()
                .map(|error| error.to_string());
            if let Some(error) = &stop_error {
                crate::warn::warn(format!("stopping timed out worker {worker}: {error}"));
            }
            post_report(
                monitor,
                task,
                timed_out_text(task, stop_error.as_deref()),
                now,
            );
        }
        WorkerEnd::Vanished => post_report(monitor, task, vanished_text(task), now),
    }
    crate::schedule_rearm::finish_worker(&monitor.schedule, &monitor.inbox, task, end, now);
}

fn settle_done(workers: &Workers, worker: &str) {
    if workers.close(worker, false).is_err() {
        warn_if_err(
            workers.stop_harness(worker),
            format!("stopping finished worker {worker}"),
        );
    }
}

fn start_task(
    monitor: &Monitor,
    fire: WorkerFire,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<std::thread::JoinHandle<()>> {
    if crate::schedule_rearm::refuse_open_branch(monitor, fire.task, now) {
        return None;
    }
    let task = begin_run(fire.task, fire.late, now);
    let offset = *chrono::Local::now().offset();
    let brief = worker_brief(&task, now, offset)?;
    if let Err(error) = monitor.schedule.save(&task) {
        crate::warn::warn(format!(
            "marking scheduled task {} running: {error}",
            task.id
        ));
        return None;
    }
    let workers = monitor.workers.clone();
    let store = monitor.schedule.clone();
    let inbox = Arc::clone(&monitor.inbox);
    let starting = Starting::enter(monitor, &task.id);
    Some(std::thread::spawn(move || {
        let _starting = starting;
        let worker = worker_id(&task.id);
        if !is_still_running(&store.load_all(), &task.id) {
            return;
        }
        let spawned = ScheduleSection::load()
            .map_err(std::io::Error::other)
            .and_then(|schedule| {
                workers.spawn(&SpawnArgs {
                    id: &worker,
                    task: &brief,
                    harness: schedule.harness,
                    model: schedule.model.as_deref(),
                    ticket: None,
                    scheduled: true,
                    phase: None,
                    target: TargetRequest::default(),
                })
            });
        let wanted = is_still_running(&store.load_all(), &task.id);
        match (spawned, wanted) {
            (Ok(_), false) => warn_if_err(
                workers.stop_harness(&worker),
                format!("stopping orphaned worker {worker}"),
            ),
            (Err(_), false) | (Ok(_), true) => {}
            (Err(error), true) => {
                let text = start_failure_text(&task.id, &error.to_string());
                let report = chat_report(&task.id, text, now);
                warn_if_err(
                    report
                        .map_err(std::io::Error::other)
                        .and_then(|report| inbox.post(&report, 0)),
                    format!("posting schedule {}", task.id),
                );
                store.remove(&task.id);
            }
        }
    }))
}

#[cfg(test)]
pub(in crate::chat) mod tests {
    use super::*;
    use crate::chat::check::CheckState;
    use crate::chat::keepalive::Stamp;
    use crate::chat::memory::Store;
    use crate::chat::monitor::ProcessMemo;
    use crate::schedule_store::ScheduleStore;
    use crate::watches::Watches;
    use crate::worker_mcp::Inbox;
    use ralph_core::chat::ResetLimits;
    use ralph_core::chat_process::{FileStamp, UsageTail};
    use ralph_core::chat_status::Status;
    use ralph_core::program_status::Phase;
    use ralph_core::schedule::TaskKind;
    use ralph_core::schedule_resume::LostTurn;
    use ralph_core::worker::{gone_path, ChildState, SessionRef};
    use std::collections::{HashMap, HashSet};
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;

    pub(in crate::chat) fn monitor(dir: &Path) -> Monitor {
        let inbox = Arc::new(Inbox::new(dir.join("inbox")));
        let store = Store::new(dir.to_path_buf());
        Monitor {
            watches: Watches::new(Arc::clone(&inbox), dir, std::time::Duration::from_secs(60)),
            schedule: ScheduleStore::new(dir.join("schedule")),
            inbox,
            store_dir: dir.to_path_buf(),
            status: Mutex::new(Status::default()),
            refresh_gate: Default::default(),
            seen: Mutex::new(HashMap::new()),
            active: Mutex::new(None),
            recent_history_tokens: 0,
            worker_check_secs: None,
            worker_quiet_secs: 0,
            auto_continue: false,
            hold_progress: false,
            workers: Workers::new(dir.to_path_buf(), PathBuf::from("ralph"), None),
            check: Mutex::new(CheckState::seeded(&store)),
            store,
            known: Mutex::new(Vec::new()),
            fresh: Mutex::new((Vec::new(), 0)),
            starting: Arc::default(),
            resuming: Mutex::new(Vec::new()),
            scheduled_reports: Default::default(),
            warned: Mutex::new(HashSet::new()),
            unrecorded: Mutex::new(HashSet::new()),
            live: Arc::new(AtomicBool::new(false)),
            last_ping: Stamp::default(),
            run: String::new(),
            reset_limits: ResetLimits {
                turns: 0,
                tokens: 0,
            },
            caps: ralph_core::chat_backend::CLAUDE,
            process: Mutex::new(ProcessMemo::default()),
            usage_tail: Mutex::new(UsageTail::starting_at(&FileStamp { id: None, len: 0 })),
            phase: Mutex::new(Phase::Turn),
            hold: Mutex::new(None),
        }
    }

    #[test]
    fn two_monitors_do_not_share_starting_ids() {
        let (first_dir, second_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let first = monitor(first_dir.path());
        let second = monitor(second_dir.path());
        let _starting = Starting::enter(&first, "task");
        assert_eq!(starting_ids(&first), vec!["task".to_string()]);
        assert!(starting_ids(&second).is_empty());
    }

    #[test]
    fn a_resumed_worker_with_an_exit_mark_fails_before_the_grace_ends() {
        let dir = tempfile::tempdir().unwrap();
        let monitor = monitor(dir.path());
        let now = chrono::Utc::now();
        let task = Task {
            id: "a".to_string(),
            kind: TaskKind::Worker {
                brief: "do it".to_string(),
            },
            follow_up: None,
            at: now,
            timeout_secs: Some(3600),
            status: TaskStatus::Running,
            late: false,
            started: None,
            deadline: None,
            repeat: None,
        };
        monitor.schedule.save(&task).unwrap();
        locked(&monitor.resuming).push(LostTurn {
            task: task.id.clone(),
            since: now,
            message: Message::Unsent,
            session: SessionRef::new(dir.path().join("claude-session/sched-a")),
            limit: None,
        });
        let mark = gone_path(dir.path(), "sched-a");
        std::fs::create_dir_all(mark.parent().unwrap()).unwrap();
        std::fs::write(mark, "claude exited").unwrap();
        finish_lost_turns(&monitor, &[], now);
        assert!(locked(&monitor.resuming).is_empty());
        let reports = monitor.inbox.peek().unwrap();
        assert!(reports[0].text.contains("needs you"), "{reports:?}");
    }

    #[test]
    fn a_resumed_worker_dead_without_a_gone_mark_fails_before_grace() {
        let dir = tempfile::tempdir().unwrap();
        let monitor = monitor(dir.path());
        let now = chrono::Utc::now();
        let task = Task {
            id: "a".to_string(),
            kind: TaskKind::Worker {
                brief: "do it".to_string(),
            },
            follow_up: None,
            at: now,
            timeout_secs: Some(3600),
            status: TaskStatus::Running,
            late: false,
            started: None,
            deadline: None,
            repeat: None,
        };
        monitor.schedule.save(&task).unwrap();
        locked(&monitor.resuming).push(LostTurn {
            task: task.id.clone(),
            since: now,
            message: Message::Unsent,
            session: SessionRef::new(dir.path().join("claude-session/sched-a")),
            limit: None,
        });
        let dead = RunningWorker {
            child: ChildState::Exited,
            ..RunningWorker::headless(
                WorkerId::parse("sched-a").unwrap(),
                ralph_core::worker::HarnessId::Claude,
            )
        };
        finish_lost_turns(&monitor, &[dead], now);
        assert!(
            locked(&monitor.resuming).is_empty(),
            "unmarked dead resumed worker should fail immediately, not wait out grace"
        );
        let reports = monitor.inbox.peek().unwrap();
        assert!(reports[0].text.contains("needs you"), "{reports:?}");
    }

    #[test]
    fn stored_workers_skips_an_exited_worker_without_a_gone_mark() {
        let dir = tempfile::tempdir().unwrap();
        let owner = dir
            .path()
            .join(ralph_core::worker::OPENCODE_OWNER_DIR)
            .join("sched-a");
        std::fs::create_dir_all(owner.parent().unwrap()).unwrap();
        std::fs::write(owner, "").unwrap();
        let pid = ralph_core::worker::agent_pid_path(dir.path(), "sched-a");
        std::fs::create_dir_all(pid.parent().unwrap()).unwrap();
        std::fs::write(pid, "2147483646").unwrap();
        let found = stored_workers(dir.path());
        assert!(
            found.is_empty(),
            "dead unmarked worker should not be returned as running: {found:?}"
        );
    }
}
