use super::{release_owner, ClaudeHost, ClaudeWorker};
use crate::codex_worker::resume::Resumed;
use crate::process_tree::{snapshot_tree, sweep_tree};
use crate::watches::locked;
use crate::worker_events::push_event;
use crate::workers::escalation::{escalate, stop_within, Escalate, Target};
use crate::workers::resume_error::ResumeError;
use ralph_core::worker::{
    escalation_due, track, HarnessId, InterruptEntry, Scope, WorkerEvent, WorkerId,
    INTERRUPT_GRACE, KILL_GRACE,
};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

impl Escalate for ClaudeWorker {
    fn take_interrupts(&self) -> (Vec<InterruptEntry>, Vec<String>) {
        locked(&self.shared.turns).escalate()
    }

    fn kill(&mut self, kill_grace: Duration) {
        if self.shared.closing.swap(true, Ordering::SeqCst) {
            return;
        }
        self.shared.permissions.drain();
        let tree = snapshot_tree(self.child.id());
        stop_within(&mut self.child, kill_grace);
        sweep_tree(&tree);
        release_owner(&self.shared, &self.owner);
    }

    fn accept(&mut self, text: String) {
        self.shared.accept(text);
    }

    fn gone(&mut self, why: &ResumeError) {
        let reason = format!("stopped after it ignored an interrupt; not resumed: {why}");
        self.shared.heartbeat.gone(&Scope::Worker, &reason);
        let scope = Scope::Worker;
        push_event(
            &self.shared.events,
            WorkerEvent::ProcessGone { scope, reason },
        );
        self.apply_events();
    }
}

impl ClaudeHost {
    pub(super) fn escalate_due(&self) {
        let now = Instant::now();
        let due: Vec<WorkerId> = locked(&self.workers)
            .iter_mut()
            .filter_map(|(id, worker)| {
                let turn = locked(&worker.shared.turns).interrupted_turn();
                worker.deadline = track(worker.deadline, turn, now);
                let pending = worker.deadline?;
                escalation_due(&pending, now, turn, INTERRUPT_GRACE).then(|| id.clone())
            })
            .collect();
        for id in due {
            let files = self.files(id.as_str());
            let target = Target {
                id: &id,
                files: &files,
            };
            escalate(&self.workers, target, KILL_GRACE, |id| self.resume_one(id));
        }
    }

    pub(super) fn resume_one(&self, key: &WorkerId) -> Result<ClaudeWorker, ResumeError> {
        let id = key.as_str();
        let files = self.files(id);
        let resumed = Resumed {
            agent: HarnessId::Claude.as_str(),
            id,
            store: &self.store_dir,
            files: &files,
        };
        resumed
            .launch(|record, request| self.launch(id, &request, Some(&record)))
            .and_then(|worker| resumed.adopt(worker, &self.closed, &*self.notice))
            .inspect_err(|error| resumed.report(error))
    }
}
