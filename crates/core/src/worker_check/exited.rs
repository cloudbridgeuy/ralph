use super::*;

fn waiting(kind: HarnessId, child: ChildState) -> WorkerObservation {
    WorkerObservation {
        id: crate::worker::WorkerId::parse("w1").unwrap(),
        kind,
        ready: true,
        blocked: false,
        waiting: true,
        unreported: false,
        reported_since_nudge: false,
        pane: None,
        activity: None,
        activity_age_secs: 0,
        auto_continue: false,
        child,
    }
}

#[test]
fn an_exited_headless_worker_posts_no_waiting_notice() {
    let silent = |obs| plan(&CheckMemory::default(), &[obs]).0;
    let exited = waiting(HarnessId::Codex, ChildState::Exited);
    assert_eq!(silent(exited.clone()), Vec::new());
    let blocked = WorkerObservation {
        blocked: true,
        kind: HarnessId::Opencode,
        ..exited
    };
    assert_eq!(silent(blocked), Vec::new());
}

#[test]
fn an_exited_tmux_worker_posts_nothing() {
    let tmux = waiting(HarnessId::ClaudeTmux, ChildState::Exited);
    assert_eq!(plan(&CheckMemory::default(), &[tmux]).0, Vec::new());
}

#[test]
fn a_blocked_tmux_worker_posts_nothing() {
    let blocked = WorkerObservation {
        blocked: true,
        ..waiting(HarnessId::ClaudeTmux, ChildState::Alive)
    };
    assert_eq!(plan(&CheckMemory::default(), &[blocked]).0, Vec::new());
}

#[test]
fn a_waiting_tmux_worker_is_nudged_without_an_attach_hint() {
    let waiting = waiting(HarnessId::ClaudeTmux, ChildState::Alive);
    let text = "Worker w1 stopped without calling report.".to_string();
    assert_eq!(
        plan(&CheckMemory::default(), &[waiting]).0,
        [
            CheckAction::Nudge("w1".to_string()),
            CheckAction::Inbox(crate::worker::WorkerId::parse("w1").unwrap(), text)
        ]
    );
}
