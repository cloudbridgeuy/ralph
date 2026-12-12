use crate::acp_worker::live::AnswerSender;
use crate::subprocess::OutputGate;
use ralph_core::worker::{
    acp_answer_choice, agy_ask_action, AgyAskAction, Choice, Classes, ClaudePermission, Grants,
    PermissionMode,
};
use std::time::Duration;

pub(super) const CANCEL_GRACE: Duration = Duration::from_secs(3);

#[derive(Debug, PartialEq, Eq)]
pub(super) enum CancelStep {
    Idle,
    Send,
    Wait,
    Kill,
}

pub(super) fn cancel_step(requested: bool, since_sent: Option<Duration>) -> CancelStep {
    match (requested, since_sent) {
        (false, _) => CancelStep::Idle,
        (true, None) => CancelStep::Send,
        (true, Some(elapsed)) if elapsed >= CANCEL_GRACE => CancelStep::Kill,
        (true, Some(_)) => CancelStep::Wait,
    }
}

pub(super) struct PendingAsk {
    pub(super) id: String,
    pub(super) missing: Classes,
    pub(super) sender: AnswerSender,
}

pub(super) fn answer_asks(gate: Option<&OutputGate>, pending: &mut Vec<PendingAsk>, deny: bool) {
    let Some(gate) = gate else { return };
    while let Some((ask, choice)) = gate.take_answer(deny) {
        if let Some(index) = pending
            .iter()
            .position(|entry| entry.id == ask.content.request_id)
        {
            let entry = pending.remove(index);
            entry
                .sender
                .send(acp_answer_choice(choice, entry.missing))
                .ok();
        }
    }
}

pub(super) struct ApprovalGate {
    permissions: PermissionMode,
    asks: u64,
    pending: Vec<PendingAsk>,
}

impl ApprovalGate {
    pub(super) fn new(permissions: PermissionMode) -> Self {
        Self {
            permissions,
            asks: 0,
            pending: Vec::new(),
        }
    }

    pub(super) fn handle(
        &mut self,
        gate: Option<&OutputGate>,
        mut ask: ClaudePermission,
        sender: AnswerSender,
        cancelled: bool,
    ) {
        let grants = gate.map_or_else(Grants::default, OutputGate::grants);
        match agy_ask_action(self.permissions, grants, &ask, cancelled) {
            AgyAskAction::AllowOnce => {
                sender.send(Choice::AllowOnce).ok();
            }
            AgyAskAction::Deny => {
                sender.send(Choice::Deny).ok();
            }
            AgyAskAction::Prompt(missing) => {
                self.asks += 1;
                let id = format!("acp-{}", self.asks);
                ask.content.request_id.clone_from(&id);
                if gate.is_some_and(|gate| gate.request_permission(ask, missing)) {
                    self.pending.push(PendingAsk {
                        id,
                        missing,
                        sender,
                    });
                } else {
                    sender.send(Choice::Deny).ok();
                }
            }
        }
    }

    pub(super) fn answer(&mut self, gate: Option<&OutputGate>, deny: bool) {
        answer_asks(gate, &mut self.pending, deny);
        if deny {
            for entry in self.pending.drain(..) {
                entry.sender.send(Choice::Deny).ok();
            }
        }
    }
}
