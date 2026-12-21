use super::{HeadlessState, Liveness, Phase, Scope, ToolMark, WorkerEvent};
use crate::worker::{
    ActivityMark, ActivityState, ChildState, ExitMark, Notice, NoticeSender, WorkerId,
};
use std::collections::BTreeMap;
use std::time::Duration;

pub const EXIT_DRAIN_GRACE: Duration = Duration::from_secs(2);
pub const UNMARKED_EXIT_GRACE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitEvidence {
    StreamClosed,
    ChildExited { held_for: Duration },
}

impl ExitEvidence {
    pub fn is_final(self) -> bool {
        match self {
            Self::StreamClosed => true,
            Self::ChildExited { held_for } => held_for >= EXIT_DRAIN_GRACE,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExitView {
    NotExited,
    Draining,
    Marked(ExitMark),
    Unmarked,
}

impl ExitView {
    pub fn observe(gone: Option<&str>, child: ChildState, unmarked_for: Duration) -> Self {
        match (gone, child) {
            (Some(text), _) => Self::Marked(ExitMark::parse(text)),
            (None, ChildState::Exited) if unmarked_for >= UNMARKED_EXIT_GRACE => Self::Unmarked,
            (None, ChildState::Exited) => Self::Draining,
            (None, ChildState::Alive | ChildState::NotSeen) => Self::NotExited,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlertKind {
    Quiet,
    ToolRunning,
    Dead { scope: Scope, reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub kind: AlertKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedAlert {
    pub worker: WorkerId,
    pub alert: Alert,
    pub mark: Option<ExitMark>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlertPost {
    Exit {
        worker: WorkerId,
        mark: ExitMark,
        text: String,
    },
    Other {
        from: NoticeSender,
        text: String,
    },
}

fn joined_workers(workers: &[WorkerId]) -> String {
    workers
        .iter()
        .map(WorkerId::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn group_alerts(alerts: Vec<ObservedAlert>) -> Vec<AlertPost> {
    let mut out = Vec::new();
    let mut servers: BTreeMap<String, (String, Vec<WorkerId>)> = BTreeMap::new();
    for ObservedAlert {
        worker,
        alert,
        mark,
    } in alerts
    {
        match (alert.kind, mark) {
            (
                AlertKind::Dead {
                    scope: Scope::Server(name),
                    reason,
                },
                _,
            ) => servers
                .entry(name)
                .or_insert_with(|| (reason, Vec::new()))
                .1
                .push(worker),
            (
                AlertKind::Dead {
                    scope: Scope::Worker,
                    ..
                },
                Some(mark),
            ) => out.push(AlertPost::Exit {
                worker,
                mark,
                text: alert.text,
            }),
            _ => out.push(AlertPost::Other {
                from: NoticeSender::Worker(worker),
                text: alert.text,
            }),
        }
    }
    out.extend(servers.into_iter().filter_map(|(name, (reason, workers))| {
        let from = NoticeSender::server(workers).ok()?;
        let text = format!(
            "{}; affected workers: {}",
            dead_text(&Scope::Server(name), &reason),
            joined_workers(from.workers())
        );
        Some(AlertPost::Other { from, text })
    }));
    out
}

fn dead_text(scope: &Scope, reason: &str) -> String {
    match scope {
        Scope::Worker => format!("worker agent connection ended: {reason}"),
        Scope::Server(name) => format!("opencode server {name} ended: {reason}"),
    }
}

pub fn liveness(
    state: &HeadlessState,
    now: u64,
    quiet_after: u64,
) -> (HeadlessState, Option<Alert>) {
    if let Liveness::Dead { scope, reason } = &state.liveness {
        if state.alerted {
            return (state.clone(), None);
        }
        let next = HeadlessState {
            alerted: true,
            ..state.clone()
        };
        let alert = Alert {
            kind: AlertKind::Dead {
                scope: scope.clone(),
                reason: reason.clone(),
            },
            text: dead_text(scope, reason),
        };
        return (next, Some(alert));
    }
    let quiet_for = now.saturating_sub(state.last_activity);
    if state.phase != Phase::Running || quiet_for < quiet_after {
        let next = HeadlessState {
            liveness: Liveness::Live,
            ..state.clone()
        };
        return (next, None);
    }
    let alert = (!state.alerted).then(|| quiet_alert(state.tool.as_deref(), now, quiet_for));
    let next = HeadlessState {
        liveness: Liveness::Quiet {
            since: state.last_activity,
        },
        alerted: true,
        ..state.clone()
    };
    (next, alert)
}

fn quiet_alert(tool: Option<&ToolMark>, now: u64, quiet_for: u64) -> Alert {
    let Some(tool) = tool else {
        return Alert {
            kind: AlertKind::Quiet,
            text: format!("quiet {quiet_for} s; may be stuck on a prompt"),
        };
    };
    let running = now.saturating_sub(tool.since);
    let more = match tool.others {
        0 => String::new(),
        others => format!(", {others} more"),
    };
    Alert {
        kind: AlertKind::ToolRunning,
        text: format!("tool {} running {running} s{more}", tool.label()),
    }
}

pub fn working_alert(alert: Alert, mark: Option<ActivityMark>, now: u64) -> Alert {
    match (&alert.kind, mark) {
        (
            AlertKind::Quiet | AlertKind::ToolRunning,
            Some(ActivityMark {
                at,
                state: ActivityState::Background,
            }),
        ) => Alert {
            kind: AlertKind::Quiet,
            text: format!(
                "said it is working; no activity for {} s",
                now.saturating_sub(at)
            ),
        },
        _ => alert,
    }
}

pub fn restore_notice(state: HeadlessState, notice: Notice) -> HeadlessState {
    match (&state.liveness, notice) {
        (Liveness::Dead { .. }, Notice::Posted) => HeadlessState {
            alerted: true,
            ..state
        },
        _ => state,
    }
}

pub fn gone_acknowledged(state: &HeadlessState) -> bool {
    state.alerted
        && matches!(
            state.liveness,
            Liveness::Dead {
                scope: Scope::Server(_),
                ..
            }
        )
}

pub fn rearm(state: HeadlessState, mark: Option<&Scope>) -> HeadlessState {
    match (&state.liveness, mark) {
        (Liveness::Dead { .. }, None)
        | (
            Liveness::Dead {
                scope: Scope::Server(_),
                ..
            },
            Some(Scope::Worker),
        ) => HeadlessState::default(),
        _ => state,
    }
}

pub fn marker_state(
    mark: Option<ActivityMark>,
    exit: Option<&ExitMark>,
    blocked: bool,
) -> (Phase, Vec<WorkerEvent>) {
    let phase = match mark {
        _ if blocked => Phase::Blocked,
        Some(mark) if mark.busy() => Phase::Running,
        Some(_) => Phase::Idle,
        None => Phase::Starting,
    };
    let events = mark
        .map(|mark| WorkerEvent::Activity { at: mark.at })
        .into_iter()
        .chain(exit.map(|mark| WorkerEvent::ProcessGone {
            scope: mark.scope.clone(),
            reason: mark.reason.clone(),
        }))
        .collect();
    (phase, events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::{reduce, ActivityState, BlockedContent};

    fn state(phase: Phase, last_activity: u64) -> HeadlessState {
        HeadlessState {
            phase,
            last_activity,
            ..HeadlessState::default()
        }
    }

    fn feed(state: &HeadlessState, event: WorkerEvent) -> HeadlessState {
        reduce(state, &event).0
    }

    #[test]
    fn a_child_exit_is_final_only_after_the_drain_grace() {
        let held = |held_for| ExitEvidence::ChildExited { held_for };
        assert!(ExitEvidence::StreamClosed.is_final());
        assert!(!held(EXIT_DRAIN_GRACE - Duration::from_millis(1)).is_final());
        assert!(held(EXIT_DRAIN_GRACE).is_final());
    }

    #[test]
    fn idle_blocked_and_starting_are_never_quiet() {
        for phase in [Phase::Idle, Phase::Blocked, Phase::Starting, Phase::Closed] {
            let (next, alert) = liveness(&state(phase, 10), 10_000, 300);
            assert_eq!((next.liveness, alert), (Liveness::Live, None));
        }
    }

    #[test]
    fn running_quiet_alerts_once() {
        let (quiet, alert) = liveness(&state(Phase::Running, 100), 400, 300);
        assert_eq!(quiet.liveness, Liveness::Quiet { since: 100 });
        assert_eq!(
            alert.map(|alert| alert.text).as_deref(),
            Some("quiet 300 s; may be stuck on a prompt")
        );
        assert_eq!(liveness(&quiet, 500, 300).1, None);
    }

    fn running_with_tool(last_activity: u64, others: usize) -> HeadlessState {
        HeadlessState {
            tool: Some(Box::new(ToolMark {
                since: 90,
                others,
                name: crate::stream::ToolName::parse_wire("Bash"),
            })),
            ..state(Phase::Running, last_activity)
        }
    }

    #[test]
    fn quiet_with_open_tool_names_the_tool() {
        let (quiet, alert) = liveness(&running_with_tool(100, 1), 400, 300);
        assert_eq!(quiet.liveness, Liveness::Quiet { since: 100 });
        assert_eq!(
            alert,
            Some(Alert {
                kind: AlertKind::ToolRunning,
                text: "tool Bash running 310 s, 1 more".into(),
            })
        );
        let (_, single) = liveness(&running_with_tool(100, 0), 400, 300);
        assert_eq!(
            single.map(|alert| alert.text).as_deref(),
            Some("tool Bash running 310 s")
        );
    }

    #[test]
    fn tool_alert_posts_once_per_episode() {
        let (quiet, alert) = liveness(&running_with_tool(100, 0), 400, 300);
        assert_eq!(alert.map(|alert| alert.kind), Some(AlertKind::ToolRunning));
        assert_eq!(liveness(&quiet, 900, 300).1, None);
    }

    #[test]
    fn quiet_after_a_tool_ends_alerts_again() {
        let (quiet, alert) = liveness(&running_with_tool(100, 0), 400, 300);
        assert_eq!(alert.map(|alert| alert.kind), Some(AlertKind::ToolRunning));
        let ended = HeadlessState {
            tool: None,
            ..feed(&quiet, WorkerEvent::Activity { at: 450 })
        };
        assert!(!ended.alerted);
        let (_, again) = liveness(&ended, 800, 300);
        assert_eq!(
            again,
            Some(Alert {
                kind: AlertKind::Quiet,
                text: "quiet 350 s; may be stuck on a prompt".into(),
            })
        );
    }

    #[test]
    fn stale_tool_mark_ignored_when_idle() {
        for phase in [Phase::Idle, Phase::Blocked] {
            let stale = HeadlessState {
                phase,
                ..running_with_tool(100, 0)
            };
            assert_eq!(liveness(&stale, 10_000, 300).1, None);
        }
    }

    #[test]
    fn activity_starts_a_new_quiet_episode() {
        let (quiet, _) = liveness(&state(Phase::Running, 100), 400, 300);
        let same = feed(&quiet, WorkerEvent::Activity { at: 100 });
        assert!(same.alerted);
        let fresh = feed(&quiet, WorkerEvent::Activity { at: 450 });
        assert_eq!(fresh.liveness, Liveness::Live);
        assert!(liveness(&fresh, 800, 300).1.is_some());
    }

    #[test]
    fn a_posted_mark_restores_alerted() {
        let gone = WorkerEvent::ProcessGone {
            scope: Scope::Worker,
            reason: "ended".into(),
        };
        let dead = feed(&state(Phase::Running, 5), gone);
        let restored = restore_notice(dead.clone(), Notice::Posted);
        assert_eq!(liveness(&restored, 6, 300).1, None);
        let pending = restore_notice(dead, Notice::Pending);
        assert!(liveness(&pending, 6, 300).1.is_some());
        let quiet = restore_notice(state(Phase::Running, 100), Notice::Posted);
        assert!(liveness(&quiet, 400, 300).1.is_some());
    }

    #[test]
    fn dead_alerts_once_and_ignores_activity() {
        let gone = WorkerEvent::ProcessGone {
            scope: Scope::Worker,
            reason: "agent acp exited".into(),
        };
        let dead = feed(&state(Phase::Running, 5), gone.clone());
        let (alerted, alert) = liveness(&dead, 6, 300);
        assert!(alert.is_some_and(|alert| alert.text.contains("agent acp exited")));
        let again = feed(&alerted, gone);
        assert_eq!(liveness(&again, 7, 300).1, None);
        let revived = feed(&again, WorkerEvent::Activity { at: 9 });
        assert_eq!(revived.last_activity, 5);
    }

    fn dead_server_state(alerted: bool) -> HeadlessState {
        HeadlessState {
            liveness: Liveness::Dead {
                scope: Scope::Server("pid 7".into()),
                reason: "exited".into(),
            },
            alerted,
            ..HeadlessState::default()
        }
    }

    #[test]
    fn only_alerted_server_death_is_acknowledged() {
        assert!(gone_acknowledged(&dead_server_state(true)));
        assert!(!gone_acknowledged(&dead_server_state(false)));
        let worker_dead = feed(
            &state(Phase::Running, 5),
            WorkerEvent::ProcessGone {
                scope: Scope::Worker,
                reason: "x".into(),
            },
        );
        let (worker_dead, _) = liveness(&worker_dead, 6, 300);
        assert!(!gone_acknowledged(&worker_dead));
        let (quiet, _) = liveness(&state(Phase::Running, 100), 400, 300);
        assert!(!gone_acknowledged(&quiet));
        assert!(!gone_acknowledged(&state(Phase::Idle, 1)));
    }

    #[test]
    fn rearm_resets_only_dead_state_without_a_marker() {
        let dead = dead_server_state(true);
        assert_eq!(rearm(dead.clone(), None), HeadlessState::default());
        let server = Scope::Server("pid 7".into());
        assert_eq!(rearm(dead.clone(), Some(&server)), dead);
        let live = state(Phase::Running, 5);
        assert_eq!(rearm(live.clone(), None), live);
        let (quiet, _) = liveness(&state(Phase::Running, 100), 400, 300);
        assert_eq!(rearm(quiet.clone(), None), quiet);
    }

    #[test]
    fn a_worker_mark_rearms_a_dead_server_state() {
        let dead = dead_server_state(true);
        assert_eq!(rearm(dead, Some(&Scope::Worker)), HeadlessState::default());
    }

    #[test]
    fn repeated_server_death_alerts_each_time_after_acknowledgement() {
        let text = "scope server pid 7\ngone";
        let tick = |previous: HeadlessState, gone: Option<&str>| {
            let mark = gone.map(ExitMark::parse);
            let (phase, events) = marker_state(ActivityMark::parse("7 idle"), mark.as_ref(), false);
            let mut current = HeadlessState {
                phase,
                ..rearm(previous, mark.as_ref().map(|mark| &mark.scope))
            };
            for event in &events {
                current = feed(&current, event.clone());
            }
            liveness(&current, 8, 300)
        };
        let (first, alert) = tick(HeadlessState::default(), Some(text));
        assert!(alert.is_some());
        assert!(gone_acknowledged(&first));
        let (still, alert) = tick(first, Some(text));
        assert_eq!(alert, None);
        assert!(gone_acknowledged(&still));
        let (cleared, alert) = tick(still, None);
        assert_eq!(alert, None);
        assert!(!gone_acknowledged(&cleared));
        let (second, alert) = tick(cleared, Some(text));
        assert!(alert.is_some());
        assert!(gone_acknowledged(&second));
    }

    fn server_dead(name: &str) -> Alert {
        let scope = Scope::Server(name.into());
        Alert {
            text: dead_text(&scope, "exited"),
            kind: AlertKind::Dead {
                scope,
                reason: "exited".into(),
            },
        }
    }

    fn quiet() -> Alert {
        Alert {
            kind: AlertKind::Quiet,
            text: "quiet".into(),
        }
    }

    fn worker(id: &str) -> WorkerId {
        WorkerId::parse(id).unwrap()
    }

    fn observed(id: &str, alert: Alert) -> ObservedAlert {
        ObservedAlert {
            worker: worker(id),
            alert,
            mark: None,
        }
    }

    #[test]
    fn one_server_death_yields_one_alert_naming_every_worker() {
        let alerts = ["C", "A", "B"]
            .map(|id| observed(id, server_dead("pid 7")))
            .to_vec();
        let grouped = group_alerts(alerts);
        let [AlertPost::Other { from, text }] = grouped.as_slice() else {
            panic!("one grouped post: {grouped:?}");
        };
        assert_eq!(from.to_string(), "server:A,B,C");
        assert!(text.contains("pid 7"));
        assert!(text.contains("exited"));
        assert!(text.ends_with("A, B, C"));
    }

    #[test]
    fn quiet_and_other_servers_stay_separate() {
        let grouped = group_alerts(vec![
            observed("A", quiet()),
            observed("B", quiet()),
            observed("C", server_dead("pid 1")),
            observed("D", server_dead("pid 2")),
        ]);
        assert_eq!(grouped.len(), 4);
        assert_eq!(
            grouped[0],
            AlertPost::Other {
                from: NoticeSender::Worker(worker("A")),
                text: "quiet".to_string()
            }
        );
        assert!(matches!(
            &grouped[2],
            AlertPost::Other { from: NoticeSender::Server { workers }, .. } if *workers == [worker("C")]
        ));
    }

    #[test]
    fn markers_map_to_phase_and_events() {
        assert_eq!(marker_state(None, None, false), (Phase::Starting, vec![]));
        assert_eq!(
            marker_state(ActivityMark::parse("7 running"), None, true).0,
            Phase::Blocked
        );
        let boom = ExitMark::parse("boom\n");
        let (phase, events) = marker_state(ActivityMark::parse("7 idle"), Some(&boom), false);
        let ended = ExitMark::parse("scope server pid 7\ngone");
        let server = marker_state(None, Some(&ended), false).1;
        assert_eq!(
            server,
            vec![WorkerEvent::ProcessGone {
                scope: Scope::Server("pid 7".into()),
                reason: "gone".into()
            }]
        );
        assert_eq!(phase, Phase::Idle);
        assert_eq!(
            events,
            vec![
                WorkerEvent::Activity { at: 7 },
                WorkerEvent::ProcessGone {
                    scope: Scope::Worker,
                    reason: "boom".into()
                }
            ]
        );
    }

    #[test]
    fn codex_episode_alerts_once_per_quiet_then_dead() {
        let mut current = feed(&HeadlessState::default(), WorkerEvent::Activity { at: 100 });
        current = feed(&current, WorkerEvent::TurnStarted);
        assert_eq!(current.phase, Phase::Running);
        let (quiet, alert) = liveness(&current, 400, 300);
        assert!(alert.is_some());
        assert_eq!(liveness(&quiet, 500, 300).1, None);
        let live = feed(&quiet, WorkerEvent::Activity { at: 600 });
        assert_eq!(live.liveness, Liveness::Live);
        let (quiet, alert) = liveness(&live, 900, 300);
        assert!(alert.is_some());
        let gone = WorkerEvent::ProcessGone {
            scope: Scope::Worker,
            reason: "codex app-server exited".into(),
        };
        let (dead, alert) = liveness(&feed(&quiet, gone), 901, 300);
        assert!(alert.is_some_and(|alert| alert.text.contains("codex app-server exited")));
        let after = feed(&dead, WorkerEvent::Activity { at: 950 });
        assert_eq!(liveness(&after, 2000, 300).1, None);
    }

    #[derive(Debug, Clone, Copy)]
    enum Happens {
        TurnStarts,
        TurnEnds,
        SaysWorking,
        Reports,
        Silence,
    }

    fn orders(length: usize) -> Vec<Vec<Happens>> {
        use Happens::{Reports, SaysWorking, Silence, TurnEnds, TurnStarts};
        (0..length).fold(vec![Vec::new()], |shorter, _| {
            shorter
                .iter()
                .flat_map(|order| {
                    [TurnStarts, TurnEnds, SaysWorking, Reports, Silence]
                        .map(|event| [order.as_slice(), &[event]].concat())
                })
                .collect()
        })
    }

    #[test]
    fn a_silent_working_worker_alerts_once_in_every_event_order() {
        for order in orders(5) {
            let (mut now, mut at, mut running, mut working) = (1, 1, false, false);
            let mut current = HeadlessState::default();
            let mut silences = BTreeMap::new();
            let mut alerts = Vec::new();
            for event in &order {
                match event {
                    Happens::TurnStarts | Happens::TurnEnds => {
                        now += 1;
                        at = now;
                        running = matches!(event, Happens::TurnStarts);
                    }
                    Happens::SaysWorking => working = true,
                    Happens::Reports => working = false,
                    Happens::Silence => now += 300,
                }
                let state = if running {
                    ActivityState::Running
                } else {
                    ActivityState::Idle
                };
                let mark = ActivityMark { at, state }.with_working(working);
                let (phase, events) = marker_state(Some(mark), None, false);
                current = HeadlessState { phase, ..current };
                for event in events {
                    current = feed(&current, event);
                }
                let (next, alert) = liveness(&current, now, 300);
                current = next;
                alerts.extend(alert.map(|alert| working_alert(alert, Some(mark), now).text));
                if (running || working) && now - at >= 300 {
                    silences.entry(at).or_insert_with(|| {
                        if running {
                            format!("quiet {} s; may be stuck on a prompt", now - at)
                        } else {
                            format!("said it is working; no activity for {} s", now - at)
                        }
                    });
                }
            }
            let expected: Vec<String> = silences.into_values().collect();
            assert_eq!(alerts, expected, "{order:?}");
        }
    }

    #[test]
    fn blocked_turn_is_never_quiet() {
        let running = feed(&HeadlessState::default(), WorkerEvent::TurnStarted);
        let blocked = feed(
            &feed(&running, WorkerEvent::Activity { at: 10 }),
            WorkerEvent::PermissionAsked(BlockedContent {
                request_id: "r".into(),
                tool: "bash".into(),
                summary: "ls".into(),
                options: Vec::new(),
                pending: Vec::new(),
            }),
        );
        assert_eq!(blocked.phase, Phase::Blocked);
        let (after, alert) = liveness(&blocked, 10_000, 300);
        assert_eq!((after.liveness, alert), (Liveness::Live, None));
        let (phase, events) = marker_state(ActivityMark::parse("10 running"), None, true);
        assert_eq!(phase, Phase::Blocked);
        let from_marker = events
            .iter()
            .fold(state(phase, 0), |acc, event| feed(&acc, event.clone()));
        assert_eq!(liveness(&from_marker, 10_000, 300).1, None);
    }
}
