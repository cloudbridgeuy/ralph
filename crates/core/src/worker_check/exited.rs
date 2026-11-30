use super::*;

fn waiting(kind: HarnessId, child: ChildState) -> WorkerObservation {
    WorkerObservation {
        id: crate::worker::WorkerId::parse("w1").unwrap(),
        session: "sess".to_string(),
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
    let tmux = waiting(HarnessId::ClaudeTmux, ChildState::Exited);
    assert_eq!(silent(tmux).len(), 1);
}
