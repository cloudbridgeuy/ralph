use super::tool_groups::stop_turn_tools;
use super::{CodexHost, CodexWorker, Pump};
use crate::process_tree::{snapshot_tree, sweep_tree};
use crate::watches::locked;
use crate::worker_events::push_event;
use crate::workers::escalation::{escalate, stop_within, Escalate, Target};
use crate::workers::resume_error::ResumeError;
use ralph_core::worker::{
    escalation_due, track, Inbound, InterruptEntry, Pending, Scope, TurnEnd, WorkerEvent, WorkerId,
    INTERRUPT_GRACE, KILL_GRACE,
};
use std::fs;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) type Drained = Arc<Mutex<Option<(Vec<InterruptEntry>, Vec<String>)>>>;

pub(super) struct Deadline {
    pending: Option<Pending>,
    drained: Drained,
}

impl Deadline {
    pub(super) fn new(drained: &Drained) -> Self {
        Self {
            pending: None,
            drained: Arc::clone(drained),
        }
    }
}

impl Pump {
    pub(super) fn check_deadline(&mut self) {
        let now = Instant::now();
        let turn = self.turns.interrupted_turn();
        let pending = track(self.deadline.pending, turn, now);
        self.deadline.pending = pending;
        if pending.is_some_and(|pending| escalation_due(&pending, now, turn, INTERRUPT_GRACE)) {
            *locked(&self.deadline.drained) = Some(self.turns.escalate());
        }
    }
}

impl CodexWorker {
    pub(super) fn sweep_tools(&self, event: &WorkerEvent) {
        if matches!(event, WorkerEvent::TurnEnded(TurnEnd::Interrupted)) {
            stop_turn_tools(self.child.id(), KILL_GRACE);
        }
    }
}

impl Escalate for CodexWorker {
    fn take_interrupts(&self) -> (Vec<InterruptEntry>, Vec<String>) {
        locked(&self.drained).take().unwrap_or_default()
    }

    fn kill(&mut self, kill_grace: Duration) {
        if self.done {
            return;
        }
        self.done = true;
        self.closing.store(true, Ordering::SeqCst);
        self.permissions.drain();
        let tree = snapshot_tree(self.child.id());
        stop_within(&mut self.child, kill_grace);
        sweep_tree(&tree);
        fs::remove_file(&self.owner).ok();
        self.usage.flush(None);
    }

    fn accept(&mut self, text: String) {
        self.replies.send(Inbound::Prompt(text)).ok();
    }

    fn gone(&mut self, why: &ResumeError) {
        let reason = format!("stopped after it ignored an interrupt; not resumed: {why}");
        self.heartbeat.gone(&Scope::Worker, &reason);
        let scope = Scope::Worker;
        push_event(&self.events, WorkerEvent::ProcessGone { scope, reason });
        self.apply_events();
    }
}

impl CodexHost {
    pub(super) fn escalate_due(&self) {
        let due: Vec<WorkerId> = locked(&self.workers)
            .iter()
            .filter(|(_, worker)| locked(&worker.drained).is_some())
            .map(|(id, _)| id.clone())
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
