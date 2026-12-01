use super::*;

use ralph_core::worker::{InterruptOutcome, Report};
use ralph_core::worker_check::last_reports;

const GRACE: Duration = Duration::from_millis(1500);

#[test]
fn a_report_marker_counts_for_one_turn_only() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("reported").join("A");
    assert!(!take_reported(&marker));
    write_file(&marker, "").unwrap();
    assert!(take_reported(&marker));
    assert!(!take_reported(&marker));
}

#[test]
fn a_reported_turn_keeps_the_report_and_writes_no_marker_again() {
    let dir = tempfile::tempdir().unwrap();
    let markers = WorkerMarkers::new(dir.path(), "A");
    let inbox = Inbox::new(dir.path().join("inbox"));
    let report = Report::from_worker(
        &WorkerId::parse("A").unwrap(),
        "2026-11-07T00:00:00Z".parse().unwrap(),
        ralph_core::worker::ReportStatus::Done,
        "ok".to_string(),
    );
    inbox.post(&report, 0).unwrap();
    write_file(&markers.reported, "").unwrap();
    let mut turns = Turns::default();
    turns.accept("task".to_string());
    let actions: Vec<Action> =
        print_turn_signals(take_reported(&markers.reported), TurnEnd::Succeeded)
            .into_iter()
            .flat_map(|signal| turns.signal(signal, false))
            .filter(performed)
            .collect();
    let mut state = HeadlessState::default();
    for action in &actions {
        assert!(!matches!(action, Action::MarkUnreported));
        if let Action::Emit(event) = action {
            let (next, effects) = reduce(&state, event);
            state = next;
            for effect in &effects {
                apply_effect(&markers, effect);
            }
        }
    }
    assert!(!markers.reported.exists());
    assert!(!markers.unreported.exists());
    assert!(!markers.waiting.exists());
    assert!(!markers.sent.exists());
    assert!(last_reports(&inbox.peek().unwrap()).contains_key("A"));
}

#[test]
fn read_plan_blocks_before_a_result() {
    assert_eq!(read_plan(None, GRACE), ReadPlan::Block);
}

#[test]
fn read_plan_waits_the_rest_of_the_grace_after_a_result() {
    assert_eq!(
        read_plan(Some(Duration::ZERO), GRACE),
        ReadPlan::Wait(GRACE)
    );
    assert_eq!(
        read_plan(Some(Duration::from_millis(500)), GRACE),
        ReadPlan::Wait(Duration::from_millis(1000))
    );
}

#[test]
fn read_plan_stops_when_the_grace_is_spent() {
    assert_eq!(read_plan(Some(GRACE), GRACE), ReadPlan::Stop);
    assert_eq!(
        read_plan(Some(Duration::from_secs(9)), GRACE),
        ReadPlan::Stop
    );
}

const PGID: u32 = 42;
const TURN: u64 = 7;
const GROUP: Group = Group {
    pgid: PGID,
    turn: TURN,
};

#[test]
fn begin_start_holds_no_interrupt() {
    assert_eq!(begin_start(), TurnProc::Starting { interrupt: false });
}

#[test]
fn interrupt_in_starting_is_held() {
    assert_eq!(
        on_interrupt(TurnProc::Starting { interrupt: false }),
        (TurnProc::Starting { interrupt: true }, InterruptPlan::Hold)
    );
    assert_eq!(
        on_interrupt(TurnProc::Starting { interrupt: true }),
        (TurnProc::Starting { interrupt: true }, InterruptPlan::Hold)
    );
}

#[test]
fn held_interrupt_is_delivered_when_the_child_exists() {
    assert_eq!(
        on_spawned(TurnProc::Starting { interrupt: true }, GROUP),
        (
            TurnProc::Running {
                pgid: PGID,
                turn: TURN
            },
            Some(GROUP)
        )
    );
}

#[test]
fn spawn_without_a_held_interrupt_sends_nothing() {
    assert_eq!(
        on_spawned(TurnProc::Starting { interrupt: false }, GROUP),
        (
            TurnProc::Running {
                pgid: PGID,
                turn: TURN
            },
            None
        )
    );
}

#[test]
fn interrupt_in_running_sends_to_the_group() {
    assert_eq!(
        on_interrupt(TurnProc::Running {
            pgid: PGID,
            turn: TURN
        }),
        (
            TurnProc::Running {
                pgid: PGID,
                turn: TURN
            },
            InterruptPlan::Send(GROUP)
        )
    );
}

#[test]
fn interrupt_in_grace_is_dropped() {
    assert_eq!(
        on_interrupt(TurnProc::Grace {
            pgid: PGID,
            turn: TURN
        }),
        (
            TurnProc::Grace {
                pgid: PGID,
                turn: TURN
            },
            InterruptPlan::Drop
        )
    );
}

#[test]
fn a_signal_counts_only_for_the_turn_it_hit() {
    assert!(sigint_hit_turn(4, 4));
    assert!(!sigint_hit_turn(3, 4));
    assert!(!sigint_hit_turn(NO_SIGINT, 0));
    assert!(!sigint_hit_turn(NO_SIGINT, u64::MAX - 1));
}

#[test]
fn interrupt_in_idle_is_dropped() {
    assert_eq!(
        on_interrupt(TurnProc::Idle),
        (TurnProc::Idle, InterruptPlan::Drop)
    );
}

#[test]
fn release_returns_to_idle_and_drops_the_held_interrupt() {
    assert_eq!(on_release(), TurnProc::Idle);
    assert_eq!(
        on_interrupt(on_release()),
        (TurnProc::Idle, InterruptPlan::Drop)
    );
}

#[test]
fn first_result_moves_running_to_grace() {
    assert_eq!(
        on_result(TurnProc::Running {
            pgid: PGID,
            turn: TURN
        }),
        TurnProc::Grace {
            pgid: PGID,
            turn: TURN
        }
    );
}

#[test]
fn result_changes_no_other_state() {
    assert_eq!(on_result(TurnProc::Idle), TurnProc::Idle);
    assert_eq!(
        on_result(TurnProc::Starting { interrupt: true }),
        TurnProc::Starting { interrupt: true }
    );
    assert_eq!(
        on_result(TurnProc::Grace {
            pgid: PGID,
            turn: TURN
        }),
        TurnProc::Grace {
            pgid: PGID,
            turn: TURN
        }
    );
}

#[test]
fn live_group_exists_only_with_a_child() {
    assert_eq!(live_group(TurnProc::Idle), None);
    assert_eq!(live_group(TurnProc::Starting { interrupt: true }), None);
    assert_eq!(
        live_group(TurnProc::Running {
            pgid: PGID,
            turn: TURN
        }),
        Some(PGID)
    );
    assert_eq!(
        live_group(TurnProc::Grace {
            pgid: PGID,
            turn: TURN
        }),
        Some(PGID)
    );
}

#[test]
fn escalation_targets_only_the_same_running_turn() {
    assert_eq!(
        escalation_target(
            TurnProc::Running {
                pgid: PGID,
                turn: TURN
            },
            GROUP
        ),
        Some(PGID)
    );
    assert_eq!(
        escalation_target(
            TurnProc::Grace {
                pgid: PGID,
                turn: TURN
            },
            GROUP
        ),
        None
    );
    assert_eq!(escalation_target(TurnProc::Idle, GROUP), None);
    assert_eq!(
        escalation_target(TurnProc::Starting { interrupt: true }, GROUP),
        None
    );
    assert_eq!(
        escalation_target(
            TurnProc::Running {
                pgid: PGID + 1,
                turn: TURN
            },
            GROUP
        ),
        None
    );
}

#[test]
fn a_reused_pid_in_a_newer_turn_is_not_escalated() {
    assert_eq!(
        escalation_target(
            TurnProc::Running {
                pgid: PGID,
                turn: TURN + 1
            },
            GROUP
        ),
        None
    );
}

#[test]
fn kill_follows_term_only_while_the_same_turn_runs() {
    let running = TurnProc::Running {
        pgid: PGID,
        turn: TURN,
    };
    assert!(kill_after_term(running, GROUP));
    assert!(!kill_after_term(
        TurnProc::Grace {
            pgid: PGID,
            turn: TURN
        },
        GROUP
    ));
    assert!(!kill_after_term(TurnProc::Idle, GROUP));
    assert!(!kill_after_term(
        TurnProc::Running {
            pgid: PGID,
            turn: TURN + 1
        },
        GROUP
    ));
}

#[test]
fn second_interrupt_after_begin_result_grace_is_dropped() {
    let turns = Mutex::new(Turns::default());
    let proc = Mutex::new(TurnProc::Idle);
    let started = {
        let mut t = locked(&turns);
        let actions = t.accept("task".into());
        bind_started_turn(&mut t, actions, 0)
    };
    assert!(started.contains(&Action::Start("task".into())));
    let (running, held) = on_spawned(begin_start(), GROUP);
    assert_eq!(held, None);
    *locked(&proc) = running;

    let first = locked(&turns).interrupt("first".into(), "e1".into());
    assert!(first.iter().any(|a| matches!(a, Action::Interrupt(_))));
    let (next, plan) = on_interrupt(*locked(&proc));
    *locked(&proc) = next;
    assert_eq!(plan, InterruptPlan::Send(GROUP));

    begin_result_grace(&turns, &proc);
    assert_eq!(
        *locked(&proc),
        TurnProc::Grace {
            pgid: PGID,
            turn: TURN
        }
    );

    let second = locked(&turns).interrupt("second".into(), "e2".into());
    assert_eq!(
        second,
        [Action::InterruptResult {
            entry: "e2".into(),
            outcome: InterruptOutcome::Dropped,
        }]
    );

    *locked(&proc) = on_release();
    let ended: Vec<Action> = print_turn_signals(false, TurnEnd::Succeeded)
        .into_iter()
        .flat_map(|signal| locked(&turns).signal(signal, false))
        .collect();
    let results: Vec<(&str, InterruptOutcome)> = ended
        .iter()
        .filter_map(|a| match a {
            Action::InterruptResult { entry, outcome } => Some((entry.as_str(), *outcome)),
            _ => None,
        })
        .collect();
    assert_eq!(results, [("e1", InterruptOutcome::Sent)]);
    assert!(ended.contains(&Action::Start("second".into())));
}
