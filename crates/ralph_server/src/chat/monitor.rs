use crate::chat::check::{CheckState, UnmarkedExit};
use crate::chat::host::{tick_events, HostEvent};
use crate::chat::keepalive::Stamp;
use crate::chat::memory::{self, Store};
use crate::chat::scheduled_reports::ScheduledReports;
use crate::chat::settle;
use crate::chat::stage;
use crate::cursor_owner::{now_secs, write_file};
use crate::schedule_store::ScheduleStore;
use crate::warn::{warn, warn_if_err};
use crate::watches::{locked, Watches};
use crate::worker_mcp::Inbox;
use crate::workers::{capture_pane, opencode_active, running_workers, Workers};
use ralph_core::chat::ResetLimits;
use ralph_core::chat_backend::Caps;
use ralph_core::chat_hold::HoldFilter;
use ralph_core::chat_memory::entries_to_shift;
use ralph_core::chat_process::{process_cell, process_usage, ProcessEnv, ProcessUsage, UsageTail};
use ralph_core::chat_status::{
    latest_states, parsed_workers, schedule_states, watch_states, worker_states, Listed,
    RunningWorker, Status,
};
use ralph_core::chat_thread_auto::split_close_reports;
use ralph_core::inbox::Selection;
use ralph_core::inbox_alert::fresh_reports;
use ralph_core::program_status::{self, report_for, Phase};
use ralph_core::schedule_resume::LostTurn;
use ralph_core::worker::{
    activity_path, blocked_path, gone_acknowledged, gone_path, group_alerts, joined_workers,
    liveness, marker_state, posted_step, ready_path, rearm, reduce, restore_notice, sent_path,
    unreported_path, vanished_claude, waiting_path, ActivityMark, AlertPost, ChildState, ExitMark,
    ExitView, HarnessId, MarkWrite, Notice, ObservedAlert, Report, ReportKind, Scope, WorkerId,
    READY_DIR,
};
use ralph_core::worker_check::{
    last_reports, plan, reported_since_nudge, CheckAction, WorkerObservation, NUDGE_TEXT,
};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const POLL: Duration = Duration::from_millis(500);

pub fn ready_ids(store_dir: &Path) -> Vec<String> {
    std::fs::read_dir(store_dir.join(READY_DIR))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

pub fn fresh_warnings(seen: &mut HashSet<String>, warnings: Vec<String>) -> Vec<String> {
    warnings
        .into_iter()
        .filter(|warning| seen.insert(warning.clone()))
        .collect()
}

struct Sighting {
    worker: WorkerId,
    child: ChildState,
    gone: Option<String>,
}

#[derive(Default)]
pub struct ProcessMemo {
    usage: Option<ProcessUsage>,
    shift: Option<usize>,
}

pub struct Monitor {
    pub inbox: Arc<Inbox>,
    pub watches: Watches,
    pub schedule: ScheduleStore,
    pub store: Store,
    pub store_dir: PathBuf,
    pub status: Mutex<Status>,
    pub seen: Mutex<HashMap<WorkerId, ReportKind>>,
    pub active: Mutex<Option<HashSet<String>>>,
    pub recent_history_tokens: usize,
    pub worker_check_secs: Option<u64>,
    pub worker_quiet_secs: u64,
    pub auto_continue: bool,
    pub hold_progress: bool,
    pub workers: Workers,
    pub check: Mutex<CheckState>,
    pub known: Mutex<Vec<Report>>,
    pub fresh: Mutex<(Vec<Report>, usize)>,
    pub starting: Arc<Mutex<Vec<String>>>,
    pub resuming: Mutex<Vec<LostTurn>>,
    pub scheduled_reports: Arc<ScheduledReports>,
    pub warned: Mutex<HashSet<String>>,
    pub unrecorded: Mutex<HashSet<String>>,
    pub live: Arc<AtomicBool>,
    pub last_ping: Stamp,
    pub run: String,
    pub reset_limits: ResetLimits,
    pub caps: Caps,
    pub process: Mutex<ProcessMemo>,
    pub usage_tail: Mutex<UsageTail>,
    pub phase: Mutex<Phase>,
    pub hold: Mutex<Option<HoldFilter>>,
}

impl Monitor {
    pub fn status(&self) -> Status {
        locked(&self.status).clone()
    }

    pub fn posted_unmarked_exits(&self) -> BTreeSet<WorkerId> {
        locked(&self.check)
            .unmarked
            .iter()
            .filter(|(_, exit)| exit.notice == Notice::Posted)
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub fn set_phase(&self, phase: Phase) {
        *locked(&self.phase) = phase;
    }

    pub fn set_hold(&self, hold: Option<HoldFilter>) {
        *locked(&self.hold) = hold;
    }

    pub fn terminal_report(&self, unread: usize) -> program_status::Report {
        let mut status = self.status();
        status.unread = unread;
        status.hold = locked(&self.hold).clone();
        report_for(*locked(&self.phase), &status)
    }

    pub fn tick_events(&self, changed: bool) -> Vec<HostEvent> {
        let (fresh, unread) = std::mem::take(&mut *locked(&self.fresh));
        tick_events(
            changed,
            self.terminal_report(self.status().unread),
            fresh,
            unread,
        )
    }

    pub fn drain(&self, selection: Selection) -> io::Result<Vec<Report>> {
        let reports = self.scheduled_reports.ingest(|| {
            let (_, reports) = split_close_reports(self.inbox.drain(selection)?);
            Ok::<_, io::Error>(reports)
        })?;
        locked(&self.seen).extend(latest_states(&reports));
        locked(&self.check).reports.extend(last_reports(&reports));
        Ok(reports)
    }

    fn observe(&self, state: &mut CheckState, worker: &RunningWorker) -> WorkerObservation {
        let id = worker.id.as_str();
        let ready = ready_path(&self.store_dir, id).exists();
        let blocked = blocked_path(&self.store_dir, id).exists();
        let waiting = waiting_path(&self.store_dir, id).exists();
        let unreported = unreported_path(&self.store_dir, id).exists();
        let reported = !sent_path(&self.store_dir, id).exists()
            && reported_since_nudge(state.reports.get(id), state.nudges.get(id));
        let pane = (matches!(worker.kind, HarnessId::ClaudeTmux)
            && !(blocked || waiting || (ready && reported)))
            .then(|| capture_pane(&worker.session))
            .flatten();
        let activity = std::fs::read_to_string(activity_path(&self.store_dir, id))
            .ok()
            .and_then(|text| ActivityMark::parse(&text));
        WorkerObservation {
            id: id.to_string(),
            session: worker.session.clone(),
            kind: worker.kind,
            ready,
            blocked,
            waiting,
            unreported,
            reported_since_nudge: reported,
            pane,
            activity: activity.map(|mark| mark.state),
            activity_age_secs: activity.map_or(0, |mark| now_secs().saturating_sub(mark.at)),
            auto_continue: self.auto_continue,
            child: worker.child,
        }
    }

    fn heartbeats(
        &self,
        state: &mut CheckState,
        running: &[RunningWorker],
        now: Instant,
    ) -> Vec<AlertPost> {
        state
            .claude_dead
            .retain(|id| gone_path(&self.store_dir, id).exists());
        state.heartbeats.retain(|id, _| {
            state.claude_dead.contains(id) || running.iter().any(|worker| worker.id.as_str() == id)
        });
        self.forget_unmarked(state, running);
        let observed: Vec<(WorkerId, ChildState)> = running
            .iter()
            .filter(|w| w.kind != HarnessId::ClaudeTmux)
            .map(|w| (w.id.clone(), w.child))
            .chain(
                state
                    .claude_dead
                    .iter()
                    .filter_map(|id| WorkerId::parse(id).ok())
                    .map(|id| (id, ChildState::NotSeen)),
            )
            .collect();
        let alerts = observed
            .into_iter()
            .filter_map(|(worker, child)| self.heartbeat(state, self.sight(worker, child), now))
            .collect();
        group_alerts(alerts)
    }

    fn forget_unmarked(&self, state: &mut CheckState, running: &[RunningWorker]) {
        let forgotten: Vec<WorkerId> = state
            .unmarked
            .keys()
            .filter(|id| {
                !running
                    .iter()
                    .any(|worker| worker.id == **id && !worker.is_live())
            })
            .cloned()
            .collect();
        for id in forgotten {
            state.unmarked.remove(&id);
            if gone_path(&self.store_dir, id.as_str()).exists() {
                continue;
            }
            if let Some(heartbeat) = state.heartbeats.remove(id.as_str()) {
                state
                    .heartbeats
                    .insert(id.to_string(), rearm(heartbeat, None));
            }
        }
    }

    fn sight(&self, worker: WorkerId, child: ChildState) -> Sighting {
        let gone = std::fs::read_to_string(gone_path(&self.store_dir, worker.as_str())).ok();
        Sighting {
            worker,
            child,
            gone,
        }
    }

    fn heartbeat(
        &self,
        state: &mut CheckState,
        sighting: Sighting,
        now: Instant,
    ) -> Option<ObservedAlert> {
        let Sighting {
            worker,
            child,
            gone,
        } = sighting;
        let id = worker.as_str();
        let activity = std::fs::read_to_string(activity_path(&self.store_dir, id)).ok();
        let blocked = blocked_path(&self.store_dir, id).exists();
        let unmarked_for = if gone.is_none() && child == ChildState::Exited {
            let exit = state
                .unmarked
                .entry(worker.clone())
                .or_insert(UnmarkedExit {
                    since: now,
                    notice: Notice::Pending,
                });
            now.saturating_duration_since(exit.since)
        } else {
            Duration::ZERO
        };
        let mark = match ExitView::observe(gone.as_deref(), child, unmarked_for) {
            ExitView::Draining => return None,
            ExitView::NotExited => None,
            ExitView::Marked(mark) => Some(mark),
            ExitView::Unmarked => Some(ExitMark::unmarked()),
        };
        let (phase, events) = marker_state(activity.as_deref(), mark.as_ref(), blocked);
        let mut current = rearm(
            state.heartbeats.remove(id).unwrap_or_default(),
            mark.as_ref().map(|mark| &mark.scope),
        );
        current.phase = phase;
        for event in &events {
            current = reduce(&current, event).0;
        }
        if let Some(mark) = &mark {
            current = restore_notice(current, mark.notice);
        }
        let (next, alert) = liveness(&current, now_secs(), self.worker_quiet_secs);
        if gone_acknowledged(&next) {
            std::fs::remove_file(gone_path(&self.store_dir, id)).ok();
        }
        state.heartbeats.insert(id.to_string(), next);
        alert.map(|alert| ObservedAlert {
            worker,
            alert,
            mark,
        })
    }

    fn post_check(&self, worker: &WorkerId, text: String) -> bool {
        let report = Report::check(worker, chrono::Utc::now(), text);
        let posted = self.inbox.post(&report, 0);
        let delivered = posted.is_ok();
        warn_if_err(posted, format!("posting check for worker {worker}"));
        delivered
    }

    fn post_named_check(&self, name: &str, text: String) {
        match WorkerId::parse(name) {
            Ok(worker) => {
                self.post_check(&worker, text);
            }
            Err(error) => warn_if_err(
                Err::<(), _>(error),
                format!("posting check for worker {name}"),
            ),
        }
    }

    fn post_alert(&self, post: AlertPost) {
        match post {
            AlertPost::Exit { worker, mark, text } => {
                if self.post_check(&worker, text) {
                    if mark == ExitMark::unmarked() {
                        self.record_unmarked_notice(&worker);
                    } else {
                        self.acknowledge_exit(&worker, &mark);
                    }
                }
            }
            AlertPost::Other { workers, text } => {
                self.post_named_check(&joined_workers(&workers), text);
            }
        }
    }

    fn record_unmarked_notice(&self, worker: &WorkerId) {
        if let Some(exit) = locked(&self.check).unmarked.get_mut(worker) {
            exit.notice = Notice::Posted;
        }
    }

    fn acknowledge_exit(&self, worker: &WorkerId, alerted: &ExitMark) {
        let path = gone_path(&self.store_dir, worker.as_str());
        let current = std::fs::read_to_string(&path)
            .ok()
            .map(|text| ExitMark::parse(&text));
        if let MarkWrite::Write(mark) = posted_step(current.as_ref(), alerted) {
            warn_if_err(
                write_file(&path, &mark.render()),
                format!("recording the exit notice of worker {worker}"),
            );
        }
    }

    fn post_unmarked_exits(&self, running: &[RunningWorker], now: Instant) {
        if self.worker_check_secs.is_none() {
            return;
        }
        let alerts = {
            let mut state = locked(&self.check);
            self.forget_unmarked(&mut state, running);
            running
                .iter()
                .filter(|worker| worker.kind != HarnessId::ClaudeTmux && !worker.is_live())
                .map(|worker| self.sight(worker.id.clone(), worker.child))
                .filter(|sighting| sighting.gone.is_none())
                .filter_map(|sighting| self.heartbeat(&mut state, sighting, now))
                .collect()
        };
        for alert in group_alerts(alerts) {
            self.post_alert(alert);
        }
    }

    pub fn check(&self) {
        let running = parsed_workers(running_workers(&self.store_dir));
        self.check_workers(running, Instant::now());
    }

    fn check_workers(&self, running: Vec<RunningWorker>, now: Instant) {
        let (actions, alerts) = {
            let mut state = locked(&self.check);
            let observations: Vec<WorkerObservation> = running
                .iter()
                .map(|worker| self.observe(&mut state, worker))
                .collect();
            state
                .nudges
                .retain(|id, _| running.iter().any(|worker| worker.id.as_str() == id));
            let alive: HashSet<String> = running
                .iter()
                .filter(|worker| matches!(worker.kind, HarnessId::ClaudeTmux))
                .map(|worker| worker.id.to_string())
                .collect();
            for id in vanished_claude(&state.claude_alive, &alive, &ready_ids(&self.store_dir)) {
                let ended = ExitMark {
                    scope: Scope::Worker,
                    reason: "tmux session ended".to_string(),
                    notice: Notice::Pending,
                };
                let marked = write_file(&gone_path(&self.store_dir, &id), &ended.render());
                warn_if_err(marked, format!("marking worker {id} gone"));
                state.claude_dead.insert(id);
            }
            state.claude_alive = alive;
            let (actions, memory) = plan(&state.memory, &observations);
            state.memory = memory;
            let alerts = self.heartbeats(&mut state, &running, now);
            for action in &actions {
                if let CheckAction::Nudge(id) = action {
                    let last = state.reports.get(id).cloned();
                    state.nudges.insert(id.clone(), last);
                }
            }
            (actions, alerts)
        };
        for action in actions {
            match action {
                CheckAction::Nudge(id) => warn_if_err(
                    self.workers.nudge(&id, NUDGE_TEXT),
                    format!("nudging worker {id}"),
                ),
                CheckAction::Inbox(id, text) => {
                    self.post_named_check(&id, text);
                }
            }
        }
        for alert in alerts {
            self.post_alert(alert);
        }
        if self.auto_continue {
            let live: Vec<RunningWorker> =
                running.into_iter().filter(RunningWorker::is_live).collect();
            self.stall_tick(&live);
        }
    }

    fn measure_shift(&self) -> Option<usize> {
        let (entries, _, warnings) = self.store.load_quiet().ok()?;
        for warning in fresh_warnings(&mut locked(&self.warned), warnings) {
            warn(warning);
        }
        Some(entries_to_shift(&entries, self.recent_history_tokens))
    }

    fn read_usage_rows(&self) -> Option<Option<ProcessUsage>> {
        let mut tail = locked(&self.usage_tail);
        let read = memory::read_usage_since(&memory::usage_path(), tail.clone(), &self.run);
        *tail = read.ok()?;
        Some(process_usage(&tail.rows))
    }

    fn reload_process(&self) {
        let usage = self.read_usage_rows();
        let shift = self.measure_shift();
        let mut memo = locked(&self.process);
        if let Some(usage) = usage {
            memo.usage = usage;
        }
        memo.shift = shift.or(memo.shift);
    }

    fn alert_fresh(&self, pending: &[Report]) {
        let mut known = locked(&self.known);
        let fresh: Vec<Report> = fresh_reports(&known, pending)
            .into_iter()
            .cloned()
            .collect();
        if !fresh.is_empty() {
            let mut queued = locked(&self.fresh);
            queued.0.extend(fresh);
            queued.1 = pending.len();
        }
        *known = pending.to_vec();
    }

    pub fn refresh(&self, with_memory: bool) -> bool {
        let peeked = self.scheduled_reports.ingest(|| self.inbox.peek());
        if let Ok(pending) = &peeked {
            self.alert_fresh(pending);
        }
        let (_, pending) = split_close_reports(peeked.unwrap_or_default());
        locked(&self.check).reports.extend(last_reports(&pending));
        let seen = {
            let mut seen = locked(&self.seen);
            seen.extend(latest_states(&pending));
            seen.clone()
        };
        let listed = running_workers(&self.store_dir);
        self.post_unmarked_exits(&parsed_workers(listed.clone()), Instant::now());
        let active = {
            let mut active = locked(&self.active);
            if with_memory {
                *active = listed
                    .iter()
                    .any(|entry| entry.harness() == HarnessId::Opencode)
                    .then(opencode_active)
                    .flatten();
            }
            active.clone()
        };
        let sent: HashSet<String> = listed
            .iter()
            .filter_map(Listed::worker)
            .filter(|worker| sent_path(&self.store_dir, worker.id.as_str()).exists())
            .map(|worker| worker.id.to_string())
            .collect();
        let blocked: HashSet<String> = listed
            .iter()
            .filter_map(Listed::worker)
            .filter(|worker| blocked_path(&self.store_dir, worker.id.as_str()).exists())
            .map(|worker| worker.id.to_string())
            .collect();
        let workers = worker_states(&listed, &seen, &sent, active.as_ref(), &blocked);
        if with_memory {
            self.reload_process();
        }
        let process = {
            let memo = locked(&self.process);
            process_cell(
                memo.usage.as_ref(),
                &ProcessEnv {
                    now: chrono::Utc::now(),
                    last_ping: *locked(&self.last_ping),
                    live: self.live.load(Ordering::SeqCst),
                    limits: self.reset_limits,
                    shift: memo.shift,
                    caps: self.caps,
                },
            )
        };
        let mut status = locked(&self.status);
        let next = Status {
            unread: pending.len(),
            closes: settle::pending(&self.store_dir),
            workers,
            watches: watch_states(&self.watches.list(), chrono::Utc::now()),
            schedule: schedule_states(
                &self.schedule.load_all(),
                chrono::Utc::now(),
                *chrono::Local::now().offset(),
            ),
            process: Some(process),
            napping: self.store.napping(),
            queue: None,
            hold: None,
            stage: stage::load(&self.store_dir).map_or(0, |stage| stage.items.len()),
        };
        let changed = *status != next;
        *status = next;
        changed
    }
}

#[cfg(test)]
mod tests;
