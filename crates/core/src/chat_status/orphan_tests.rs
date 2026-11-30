use super::*;

#[test]
fn orphan_hint_lists_a_ready_worker_whose_headless_child_exited() {
    let ready = ["E1".to_string()];
    let unparsed_ready = ["bad_id".to_string()];
    for harness in HarnessId::ALL
        .into_iter()
        .filter(|harness| *harness != HarnessId::ClaudeTmux)
    {
        let live = RunningWorker::headless(WorkerId::parse("E1").unwrap(), harness);
        assert_eq!(
            orphan_hint(&ready, &[Listed::Worker(live.clone())], &[], &[]),
            None,
            "{harness:?}"
        );
        let unparsed = Listed::headless(&unparsed_ready[0], harness);
        assert!(unparsed.worker().is_none(), "{harness:?}");
        assert_eq!(
            orphan_hint(&unparsed_ready, &[unparsed], &[], &[]),
            None,
            "{harness:?}"
        );
        let running = [Listed::Worker(RunningWorker {
            child: ChildState::Exited,
            ..live
        })];
        assert_eq!(orphan_hint(&ready, &running, &[], &ready), None);
        assert_eq!(
            orphan_hint(&ready, &running, &[], &[]),
            orphan_hint(&ready, &[], &[], &[]),
            "{harness:?}"
        );
    }
}
