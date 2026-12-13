use crate::acp_worker::live::{AcpEvent, AcpLive, AnswerSender, TurnUsage};
use crate::chat::backend::{ChatSession, TurnIo};
use crate::subprocess::{
    Display, Invocation, OutputGate, Pump, SpinnerSubprocessConfig, StreamingSubprocessResult,
    SubprocessError, EXIT_CODE_INTERRUPTED,
};
use ralph_core::cancel::CancelToken;
use ralph_core::chat_thinking::Thought;
use ralph_core::stream::blocks::VerboseToolsConfig;
use ralph_core::worker::{
    acp_answer_choice, agy_ask_action, AgyAskAction, AgyEvent, AgyStream, Choice, Classes,
    ClaudePermission, Grants, PermissionMode, StopReason,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) fn spinner_config(program: &'static str, io: &TurnIo) -> SpinnerSubprocessConfig {
    SpinnerSubprocessConfig {
        command: Invocation {
            program,
            args: Vec::new(),
            env: Vec::new(),
            cwd: None,
        },
        timeout_secs: None,
        verbose_tools: VerboseToolsConfig::new(),
        show_tools: io.show_tools,
        terminated: io.terminated,
        sink: Arc::clone(&io.sink),
        gate: io.gate.clone(),
        interrupt: None,
        stdin: None,
    }
}

const POLL: Duration = Duration::from_millis(100);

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

pub(super) struct AcpChatSession {
    live: Option<AcpLive>,
    config: SpinnerSubprocessConfig,
    approvals: ApprovalGate,
}

enum Ended {
    Done,
    Interrupted { kill: bool },
    Failed(String),
}

impl AcpChatSession {
    pub(super) fn new(
        live: Option<AcpLive>,
        config: SpinnerSubprocessConfig,
        permissions: PermissionMode,
    ) -> Self {
        Self {
            live,
            config,
            approvals: ApprovalGate::new(permissions),
        }
    }

    fn drive(
        &mut self,
        text: &str,
        cancel: &CancelToken,
        pump: &mut Pump,
    ) -> Result<Ended, SubprocessError> {
        let live = self.live.as_mut().ok_or(SubprocessError::Stale)?;
        live.prompt(text).map_err(|_| SubprocessError::Stale)?;
        let mut cancel_sent: Option<Instant> = None;
        let mut stream = AgyStream::for_model(live.model());
        loop {
            let requested = cancel.is_cancelled() || (self.config.terminated)();
            match cancel_step(requested, cancel_sent.map(|at| at.elapsed())) {
                CancelStep::Send => {
                    pump.close_thinking();
                    self.approvals.answer(self.config.gate.as_deref(), true);
                    if let Some(live) = self.live.as_ref() {
                        live.cancel();
                    }
                    cancel_sent = Some(Instant::now());
                }
                CancelStep::Kill => {
                    for event in stream.finish(StopReason::Cancelled, None) {
                        pump.event(event);
                        pump.flush_prose();
                    }
                    return Ok(Ended::Interrupted { kill: true });
                }
                CancelStep::Idle | CancelStep::Wait => {}
            }
            let event = match self.live.as_mut() {
                Some(live) => match live.next(POLL) {
                    None if !live.is_alive() => {
                        return Ok(Ended::Failed(format!(
                            "{} exited during the turn",
                            self.config.command.program
                        )))
                    }
                    other => other,
                },
                None => return Err(SubprocessError::Stale),
            };
            match event {
                None => pump.tick_gap(pump.gate_paused()),
                Some(AcpEvent::Update(update)) => {
                    let (events, thought) = stream.chat_update(&update);
                    if matches!(thought, Some(Thought::End)) {
                        pump.thinking(Thought::End);
                    }
                    for event in events {
                        pump.event(event);
                        pump.flush_prose();
                    }
                    if let Some(Thought::Chunk(text)) = thought {
                        pump.thinking(Thought::Chunk(text));
                    }
                }
                Some(AcpEvent::Ask(ask, sender)) => {
                    pump.close_thinking();
                    self.approvals.handle(
                        self.config.gate.as_deref(),
                        ask,
                        sender,
                        cancel_sent.is_some(),
                    );
                }
                Some(AcpEvent::Done { stop_reason, usage }) => {
                    pump.close_thinking();
                    let events = match usage {
                        Some(TurnUsage::Fx(usage)) => {
                            let usage = match usage {
                                Ok(usage) => Some(usage),
                                Err(message) => {
                                    eprintln!("{message}");
                                    None
                                }
                            };
                            stream.finish(stop_reason, usage)
                        }
                        Some(TurnUsage::Agy(usage)) => stream.events(&AgyEvent::Done {
                            stop_reason,
                            usage: Some(&usage),
                        }),
                        None => stream.events(&AgyEvent::Done {
                            stop_reason,
                            usage: None,
                        }),
                    };
                    for event in events {
                        pump.event(event);
                        pump.flush_prose();
                    }
                    return Ok(if cancel_sent.is_some() {
                        Ended::Interrupted { kill: false }
                    } else {
                        Ended::Done
                    });
                }
                Some(AcpEvent::Failed(message)) => return Ok(Ended::Failed(message)),
            }
            self.approvals
                .answer(self.config.gate.as_deref(), cancel_sent.is_some());
        }
    }
}

impl ChatSession for AcpChatSession {
    fn turn(
        &mut self,
        prompt: &str,
        cancel: &CancelToken,
    ) -> Result<StreamingSubprocessResult, SubprocessError> {
        let mut pump = Pump::start(&self.config, Display::Shown);
        let ended = self.drive(prompt, cancel, &mut pump);
        self.approvals.answer(self.config.gate.as_deref(), true);
        if let Some(gate) = &self.config.gate {
            gate.cancel_permission(None);
        }
        match ended? {
            Ended::Done => Ok(pump.finish_events(0)),
            Ended::Interrupted { kill } => {
                if kill {
                    self.live = None;
                }
                let partial = pump.finish_events(EXIT_CODE_INTERRUPTED);
                if cancel.is_cancelled() {
                    Ok(partial)
                } else {
                    Err(SubprocessError::Interrupted {
                        partial_result: Box::new(partial),
                    })
                }
            }
            Ended::Failed(message) => {
                self.live = None;
                Err(SubprocessError::OutputCaptureFailed(message))
            }
        }
    }

    fn ping(
        &mut self,
        _prompt: &str,
        _timeout: Duration,
    ) -> Result<StreamingSubprocessResult, SubprocessError> {
        Err(SubprocessError::OutputCaptureFailed(format!(
            "{} sessions have no keepalive ping",
            self.config.command.program
        )))
    }

    fn is_alive(&mut self) -> bool {
        self.live.as_mut().is_some_and(AcpLive::is_alive)
    }

    fn discard(&mut self) {
        self.live = None;
    }
}
