use super::cursor_worker::CursorWorker;
use super::{journal, AcpWorker, CursorHost};
use crate::process_tree::{snapshot_tree, sweep_tree};
use crate::subprocess::unregister_group;
use crate::watches::locked;
use crate::worker_events::push_event;
use crate::workers::escalation::{escalate, stop_within, Escalate, Target};
use crate::workers::resume_error::ResumeError;
use ralph_core::worker::{
    escalation_due, track, InterruptEntry, Scope, WorkerCommand, WorkerEvent, WorkerId,
    INTERRUPT_GRACE, KILL_GRACE,
};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

impl AcpWorker {
    fn interrupted_turn(&self) -> Option<u64> {
        let generation = self.generation.load(Ordering::SeqCst);
        let pending = locked(&self.cancellation).pending();
        (!generation.is_multiple_of(2) && pending).then_some(generation)
    }
}

impl Escalate for CursorWorker {
    fn take_interrupts(&self) -> (Vec<InterruptEntry>, Vec<String>) {
        let Self::Acp(worker) = self else {
            return (Vec::new(), Vec::new());
        };
        let (entries, held) = locked(&worker.cancellation).take();
        let texts = held
            .into_iter()
            .map(|(text, receipt)| {
                if let Some(dir) = &worker.journal {
                    journal::finish(dir, Some(&receipt));
                }
                text
            })
            .collect();
        (entries, texts)
    }

    fn kill(&mut self, kill_grace: Duration) {
        let Self::Acp(worker) = self else {
            return;
        };
        worker.begin_stop();
        let tree = snapshot_tree(worker.child.id());
        stop_within(&mut worker.child, kill_grace);
        sweep_tree(&tree);
        worker.exit_seen = true;
        unregister_group(worker.child.id());
        worker.finished.recv_timeout(kill_grace).ok();
    }

    fn accept(&mut self, text: String) {
        self.send(WorkerCommand::Prompt(text)).ok();
    }

    fn gone(&mut self, why: &ResumeError) {
        let Self::Acp(worker) = self else {
            return;
        };
        let reason = format!("stopped after it ignored an interrupt; not resumed: {why}");
        worker.permissions.heartbeat.gone(&Scope::Worker, &reason);
        let scope = Scope::Worker;
        push_event(&worker.events, WorkerEvent::ProcessGone { scope, reason });
        worker.apply_events();
    }
}

impl CursorHost {
    pub(super) fn escalate_due(&self) {
        let now = Instant::now();
        let due: Vec<WorkerId> = self
            .workers()
            .iter_mut()
            .filter_map(|(id, worker)| {
                let CursorWorker::Acp(worker) = worker else {
                    return None;
                };
                let turn = worker.interrupted_turn();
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
}
