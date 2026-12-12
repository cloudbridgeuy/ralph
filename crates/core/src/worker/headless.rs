use super::{
    interrupt_reply, BlockedContent, HarnessId, InterruptOutcome, PermissionAnswer, TurnEnd,
};

mod liveness;
mod tools;
pub use liveness::*;
pub use tools::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    Spawn,
    Prompt,
    Interrupt,
    PermAsk,
    PermYolo,
    Resume,
    Model,
    Report,
    Close,
    Heartbeat,
    Unattended,
}

impl Feature {
    pub const ALL: [Feature; 11] = [
        Self::Spawn,
        Self::Prompt,
        Self::Interrupt,
        Self::PermAsk,
        Self::PermYolo,
        Self::Resume,
        Self::Model,
        Self::Report,
        Self::Close,
        Self::Heartbeat,
        Self::Unattended,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Spawn => "spawn",
            Self::Prompt => "prompt",
            Self::Interrupt => "interrupt",
            Self::PermAsk => "perm-ask",
            Self::PermYolo => "perm-yolo",
            Self::Resume => "resume",
            Self::Model => "model",
            Self::Report => "report",
            Self::Close => "close",
            Self::Heartbeat => "heartbeat",
            Self::Unattended => "unattended",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    Full,
    Partial(&'static str),
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    harness: HarnessId,
}

impl Capabilities {
    pub fn support(&self, feature: Feature) -> Support {
        use Feature::*;
        use Support::{Full, Partial};
        match (self.harness, feature) {
            (HarnessId::Agy, Unattended) => Partial(
                "protocol-raised requests only; a scheduled spawn needs agy's enableTerminalSandbox; live containment of writes outside the worktree is unproven",
            ),
            (HarnessId::Cursor | HarnessId::Opencode, Unattended) => Support::None,
            (HarnessId::Codex, Unattended) => Partial(
                "workspace-write sandbox on the worktree and the git paths a commit needs; shell writes outside and to the rest of the shared .git, its root included, are blocked; the worktree's own config.worktree, where the push-guard settings live, stays writable; approval requests are refused",
            ),
            (HarnessId::Claude, Unattended) => Partial(
                "auto mode with a bash sandbox on the worktree and the git paths a commit needs; writes outside, to .git's config, hooks, ralph-schedule-hooks, info, HEAD and index, to the worktree's own config.worktree and to other worktrees' git dirs are blocked; the shell can still create new files in the shared .git root; the sandbox blocks network; git push, gh pr, gh api and mcptools escapes are refused",
            ),
            (HarnessId::Agy, Spawn | Prompt | Close | Model | Report | PermYolo | Resume) => Full,
            (HarnessId::Agy, Interrupt) => Partial(
                "an ignored cancel is stopped after 10 s and reloaded with session/load; reload after SIGKILL is stub-verified, not probed on real agy",
            ),
            (HarnessId::Agy, PermAsk) => Partial("protocol-raised requests only"),
            (HarnessId::Agy, Heartbeat) => Partial(
                "tool in flight from a recorded ACP fixture through the typed handler; no stub agy process check",
            ),
            (HarnessId::Cursor, Spawn | Prompt | PermAsk | PermYolo | Report | Model | Close) => Full,
            (HarnessId::Cursor, Interrupt) => Partial(
                "print mode stops the turn within 3.5 s; resumed legacy ACP workers: outcome unknown after 30 s",
            ),
            (HarnessId::Cursor, Resume) => Partial(
                "print mode passes --resume <chat id>, not live verified; legacy ACP records need session/load",
            ),
            (HarnessId::Cursor, Heartbeat) => Partial(
                "tool in flight from hand-built stream-json shapes; not recorded from a real agent run",
            ),
            (HarnessId::Opencode, Spawn | Prompt | Resume | Model | Report | Interrupt) => Full,
            (HarnessId::Opencode, PermAsk) => {
                Partial("edit, shell, external; saved opencode grants skip the ask")
            }
            (HarnessId::Opencode, PermYolo) => Full,
            (HarnessId::Opencode, Close) => {
                Partial("snapshot history stays in opencode's data dir")
            }
            (HarnessId::Opencode, Heartbeat) => {
                Partial("per-session SSE activity; one alert per shared-server death; no tool-state event; a silent tool can yield false Quiet")
            }
            (HarnessId::Codex, Spawn | Prompt | Report | Model | Close | Interrupt | Heartbeat) => {
                Full
            }
            (HarnessId::Codex, PermAsk) => Partial("protocol-raised requests only"),
            (HarnessId::Codex, PermYolo) => Partial(
                "accepts commands, file changes and MCP tool calls that offer accept; grants and other elicitations wait",
            ),
            (HarnessId::Codex, Resume) => {
                Partial("needs saved history, worktree and codex login")
            }
            (
                HarnessId::Claude,
                Spawn | Prompt | Report | Model | Close | PermAsk | PermYolo | Interrupt | Heartbeat,
            ) => Full,
            (HarnessId::Claude, Resume) => Partial(
                "same cwd is kept; a changed [claude] config_dir makes --resume miss the transcript",
            ),
        }
    }
}

pub fn capabilities(harness: HarnessId) -> Capabilities {
    Capabilities { harness }
}

pub fn describe(caps: &Capabilities, feature: Feature) -> String {
    let prefix = format!("{} {}", caps.harness.as_str(), feature.name());
    match caps.support(feature) {
        Support::Full => format!("{prefix}: full"),
        Support::Partial(reason) => format!("{prefix}: partial, {reason}"),
        Support::None => format!("{prefix}: not supported"),
    }
}

pub fn model_refusal(harness: HarnessId) -> String {
    let accepting = HarnessId::ALL
        .into_iter()
        .filter(|candidate| capabilities(*candidate).support(Feature::Model) != Support::None)
        .map(HarnessId::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "{} does not accept a model; harnesses that do: {accepting}",
        harness.as_str()
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnSpec {
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerCommand {
    Spawn(SpawnSpec),
    Prompt(String),
    Interrupt(String),
    AnswerPermission(PermissionAnswer),
    Resume,
    Close,
}

impl WorkerCommand {
    pub fn feature(&self) -> Feature {
        match self {
            Self::Spawn(SpawnSpec { model: Some(_) }) => Feature::Model,
            Self::Spawn(_) => Feature::Spawn,
            Self::Prompt(_) => Feature::Prompt,
            Self::Interrupt(_) => Feature::Interrupt,
            Self::AnswerPermission { .. } => Feature::PermAsk,
            Self::Resume => Feature::Resume,
            Self::Close => Feature::Close,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerEvent {
    Ready,
    TurnStarted,
    TurnEnded(TurnEnd),
    PermissionAsked(BlockedContent),
    PermissionSettled,
    Reported,
    Interrupted { id: String, outcome: Option<bool> },
    Closed,
    Unsupported { feature: Feature, reason: String },
    Activity { at: u64 },
    ProcessGone { scope: Scope, reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Worker,
    Server(String),
}

impl Scope {
    pub fn ends_worker(&self) -> bool {
        matches!(self, Self::Worker)
    }
}

pub fn decide(caps: &Capabilities, command: WorkerCommand) -> Result<WorkerCommand, WorkerEvent> {
    let feature = command.feature();
    match caps.support(feature) {
        Support::None => Err(WorkerEvent::Unsupported {
            feature,
            reason: if feature == Feature::Model {
                model_refusal(caps.harness)
            } else {
                describe(caps, feature)
            },
        }),
        _ => Ok(command),
    }
}

pub fn unsupported_reason(harness: HarnessId, command: WorkerCommand) -> Option<String> {
    decide(&capabilities(harness), command)
        .err()
        .map(|event| match event {
            WorkerEvent::Unsupported { reason, .. } => reason,
            other => format!("{other:?}"),
        })
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Starting,
    Idle,
    Running,
    Blocked,
    Closed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeadlessState {
    pub phase: Phase,
    pub last_activity: u64,
    pub liveness: Liveness,
    pub alerted: bool,
    pub tool: Option<Box<ToolMark>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Liveness {
    #[default]
    Live,
    Quiet {
        since: u64,
    },
    Dead {
        scope: Scope,
        reason: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Marker {
    Ready,
    Reported,
    Blocked,
    Waiting,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadlessEffect {
    Set(Marker),
    Clear(Marker),
    Publish(BlockedContent),
    ReplyText(String),
}

pub fn reduce(state: &HeadlessState, event: &WorkerEvent) -> (HeadlessState, Vec<HeadlessEffect>) {
    use HeadlessEffect::{Clear, Publish, ReplyText, Set};
    let at = |phase| HeadlessState {
        phase,
        ..state.clone()
    };
    let same = state.clone();
    match event {
        WorkerEvent::Ready => (at(Phase::Idle), vec![Set(Marker::Ready)]),
        WorkerEvent::TurnStarted => (at(Phase::Running), vec![Clear(Marker::Waiting)]),
        WorkerEvent::TurnEnded(_) => (at(Phase::Idle), vec![Clear(Marker::Blocked)]),
        WorkerEvent::PermissionAsked(content) => {
            (at(Phase::Blocked), vec![Publish(content.clone())])
        }
        WorkerEvent::PermissionSettled => (at(Phase::Running), vec![Clear(Marker::Blocked)]),
        WorkerEvent::Reported => (same, vec![Set(Marker::Reported)]),
        WorkerEvent::Interrupted { id, outcome } => (
            same,
            vec![ReplyText(interrupt_reply(
                id,
                outcome.map(InterruptOutcome::from),
            ))],
        ),
        WorkerEvent::Closed => (
            at(Phase::Closed),
            vec![
                Clear(Marker::Ready),
                Clear(Marker::Blocked),
                Clear(Marker::Waiting),
            ],
        ),
        WorkerEvent::Unsupported { reason, .. } => (same, vec![ReplyText(reason.clone())]),
        WorkerEvent::Activity { at } => {
            let fresh =
                *at > state.last_activity && !matches!(state.liveness, Liveness::Dead { .. });
            let next = if fresh {
                HeadlessState {
                    last_activity: *at,
                    liveness: Liveness::Live,
                    alerted: false,
                    ..state.clone()
                }
            } else {
                same
            };
            (next, Vec::new())
        }
        WorkerEvent::ProcessGone { scope, reason } => {
            let next = match state.liveness {
                Liveness::Dead { .. } => same,
                _ => HeadlessState {
                    liveness: Liveness::Dead {
                        scope: scope.clone(),
                        reason: reason.clone(),
                    },
                    alerted: false,
                    ..same
                },
            };
            (next, Vec::new())
        }
    }
}

pub trait HeadlessWorker: Send {
    fn capabilities(&self) -> &Capabilities;
    fn send(&mut self, command: WorkerCommand) -> Result<(), String>;
    fn poll(&mut self) -> Vec<WorkerEvent>;
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAUDE_UNATTENDED: &str = "auto mode with a bash sandbox on the worktree and the git paths a commit needs; writes outside, to .git's config, hooks, ralph-schedule-hooks, info, HEAD and index, to the worktree's own config.worktree and to other worktrees' git dirs are blocked; the shell can still create new files in the shared .git root; the sandbox blocks network; git push, gh pr, gh api and mcptools escapes are refused";
    const CLAUDE_RESUME: &str =
        "same cwd is kept; a changed [claude] config_dir makes --resume miss the transcript";
    const CODEX_UNATTENDED: &str = "workspace-write sandbox on the worktree and the git paths a commit needs; shell writes outside and to the rest of the shared .git, its root included, are blocked; the worktree's own config.worktree, where the push-guard settings live, stays writable; approval requests are refused";
    const AGY_UNATTENDED: &str = "protocol-raised requests only; a scheduled spawn needs agy's enableTerminalSandbox; live containment of writes outside the worktree is unproven";
    const AGY_INTERRUPT: &str = "an ignored cancel is stopped after 10 s and reloaded with session/load; reload after SIGKILL is stub-verified, not probed on real agy";
    const CODEX_YOLO: &str = "accepts commands, file changes and MCP tool calls that offer accept; grants and other elicitations wait";

    #[test]
    fn codex_cells_match_the_probed_matrix() {
        let caps = capabilities(HarnessId::Codex);
        for feature in Feature::ALL {
            let expected = match feature {
                Feature::Spawn
                | Feature::Prompt
                | Feature::Report
                | Feature::Model
                | Feature::Close
                | Feature::Interrupt
                | Feature::Heartbeat => Support::Full,
                Feature::PermAsk => Support::Partial("protocol-raised requests only"),
                Feature::PermYolo => Support::Partial(CODEX_YOLO),
                Feature::Resume => {
                    Support::Partial("needs saved history, worktree and codex login")
                }
                Feature::Unattended => Support::Partial(CODEX_UNATTENDED),
            };
            assert_eq!(caps.support(feature), expected, "{feature:?}");
            if let Some(command) = command_for(feature) {
                assert_eq!(unsupported_reason(HarnessId::Codex, command), None);
            }
        }
    }

    #[test]
    fn claude_cells_match_the_s2_matrix() {
        let caps = capabilities(HarnessId::Claude);
        for feature in Feature::ALL {
            let expected = match feature {
                Feature::Spawn
                | Feature::Prompt
                | Feature::Report
                | Feature::Model
                | Feature::Close
                | Feature::PermAsk
                | Feature::PermYolo
                | Feature::Interrupt
                | Feature::Heartbeat => Support::Full,
                Feature::Resume => Support::Partial(CLAUDE_RESUME),
                Feature::Unattended => Support::Partial(CLAUDE_UNATTENDED),
            };
            assert_eq!(caps.support(feature), expected, "{feature:?}");
        }
    }

    #[test]
    fn cursor_cells_match_the_print_matrix() {
        let caps = capabilities(HarnessId::Cursor);
        for feature in Feature::ALL {
            let expected = match feature {
                Feature::Spawn
                | Feature::Prompt
                | Feature::PermAsk
                | Feature::PermYolo
                | Feature::Report
                | Feature::Model
                | Feature::Close => Support::Full,
                Feature::Interrupt => Support::Partial(
                    "print mode stops the turn within 3.5 s; resumed legacy ACP workers: outcome unknown after 30 s",
                ),
                Feature::Resume => Support::Partial(
                    "print mode passes --resume <chat id>, not live verified; legacy ACP records need session/load",
                ),
                Feature::Heartbeat => Support::Partial(
                    "tool in flight from hand-built stream-json shapes; not recorded from a real agent run",
                ),
                Feature::Unattended => Support::None,
            };
            assert_eq!(caps.support(feature), expected, "{feature:?}");
        }
    }

    #[test]
    fn agy_cells_match_the_live_run() {
        let caps = capabilities(HarnessId::Agy);
        for feature in Feature::ALL {
            let expected = match feature {
                Feature::Spawn
                | Feature::Prompt
                | Feature::PermYolo
                | Feature::Resume
                | Feature::Model
                | Feature::Report
                | Feature::Close => Support::Full,
                Feature::Interrupt => Support::Partial(AGY_INTERRUPT),
                Feature::PermAsk => Support::Partial("protocol-raised requests only"),
                Feature::Unattended => Support::Partial(AGY_UNATTENDED),
                Feature::Heartbeat => Support::Partial(
                    "tool in flight from a recorded ACP fixture through the typed handler; no stub agy process check",
                ),
            };
            assert_eq!(caps.support(feature), expected, "{feature:?}");
        }
    }

    fn command_for(feature: Feature) -> Option<WorkerCommand> {
        match feature {
            Feature::Spawn => Some(WorkerCommand::Spawn(SpawnSpec { model: None })),
            Feature::Model => Some(WorkerCommand::Spawn(SpawnSpec {
                model: Some("m".into()),
            })),
            Feature::Prompt => Some(WorkerCommand::Prompt("p".into())),
            Feature::Interrupt => Some(WorkerCommand::Interrupt("i".into())),
            Feature::PermAsk => Some(WorkerCommand::AnswerPermission(PermissionAnswer {
                request_id: "r".into(),
                option_id: "o".into(),
            })),
            Feature::Resume => Some(WorkerCommand::Resume),
            Feature::Close => Some(WorkerCommand::Close),
            Feature::PermYolo | Feature::Report | Feature::Heartbeat | Feature::Unattended => None,
        }
    }

    fn content() -> BlockedContent {
        BlockedContent {
            request_id: "r".into(),
            tool: "bash".into(),
            summary: "ls".into(),
            options: Vec::new(),
            pending: Vec::new(),
        }
    }

    #[test]
    fn matrix_matches_decide_and_describe() {
        for harness in HarnessId::ALL {
            let caps = capabilities(harness);
            for feature in Feature::ALL {
                match caps.support(feature) {
                    Support::None => {
                        assert!(describe(&caps, feature).ends_with(": not supported"));
                        if let Some(command) = command_for(feature) {
                            let err = decide(&caps, command).unwrap_err();
                            assert!(
                                matches!(err, WorkerEvent::Unsupported { feature: f, .. } if f == feature)
                            );
                        }
                    }
                    Support::Partial(reason) => {
                        assert!(describe(&caps, feature).contains(reason));
                    }
                    Support::Full => assert!(describe(&caps, feature).ends_with(": full")),
                }
            }
        }
    }

    #[test]
    fn unattended_support_names_each_harness_limit() {
        for harness in HarnessId::ALL {
            let expected = match harness {
                HarnessId::Claude => Support::Partial(CLAUDE_UNATTENDED),
                HarnessId::Codex => Support::Partial(CODEX_UNATTENDED),
                HarnessId::Agy => Support::Partial(AGY_UNATTENDED),
                HarnessId::Cursor | HarnessId::Opencode => Support::None,
            };
            assert_eq!(
                capabilities(harness).support(Feature::Unattended),
                expected,
                "{harness:?}"
            );
        }
    }

    #[test]
    fn opencode_yolo_is_full_and_ask_names_its_gaps() {
        let caps = capabilities(HarnessId::Opencode);
        assert_eq!(caps.support(Feature::PermYolo), Support::Full);
        assert_eq!(
            caps.support(Feature::PermAsk),
            Support::Partial("edit, shell, external; saved opencode grants skip the ask")
        );
        assert_eq!(caps.support(Feature::Unattended), Support::None);
    }

    #[test]
    fn opencode_heartbeat_names_the_missing_tool_event() {
        assert_eq!(
            capabilities(HarnessId::Opencode).support(Feature::Heartbeat),
            Support::Partial(
                "per-session SSE activity; one alert per shared-server death; no tool-state event; a silent tool can yield false Quiet"
            )
        );
    }

    #[test]
    fn interrupt_cells_claude_codex_full_agy_partial() {
        for harness in [HarnessId::Claude, HarnessId::Codex] {
            let caps = capabilities(harness);
            assert_eq!(
                caps.support(Feature::Interrupt),
                Support::Full,
                "{harness:?}"
            );
        }
        assert_eq!(
            capabilities(HarnessId::Agy).support(Feature::Interrupt),
            Support::Partial(AGY_INTERRUPT)
        );
    }

    #[test]
    fn opencode_interrupt_is_full() {
        let caps = capabilities(HarnessId::Opencode);
        assert_eq!(caps.support(Feature::Interrupt), Support::Full);
    }

    #[test]
    fn model_refusal_names_accepting_harnesses() {
        assert_eq!(
            model_refusal(HarnessId::Cursor),
            "cursor does not accept a model; harnesses that do: agy, opencode, cursor, codex, claude"
        );
    }

    #[test]
    fn decide_accepts_a_cursor_model() {
        let spec = SpawnSpec {
            model: Some("gpt-5".into()),
        };
        assert_eq!(
            decide(
                &capabilities(HarnessId::Cursor),
                WorkerCommand::Spawn(spec.clone())
            ),
            Ok(WorkerCommand::Spawn(spec))
        );
    }

    #[test]
    fn describe_reports_cursor_model_as_full() {
        assert_eq!(
            describe(&capabilities(HarnessId::Cursor), Feature::Model),
            "cursor model: full"
        );
    }

    #[test]
    fn model_refusal_follows_matrix() {
        for harness in HarnessId::ALL {
            let accepts = capabilities(harness).support(Feature::Model) != Support::None;
            for asking in HarnessId::ALL {
                let listed = model_refusal(asking)
                    .split_once("harnesses that do: ")
                    .map(|(_, list)| list.split(", ").any(|name| name == harness.as_str()))
                    .unwrap_or(false);
                assert_eq!(listed, accepts);
            }
        }
    }

    #[test]
    fn reduce_maps_each_event() {
        use HeadlessEffect::*;
        let from = |phase| HeadlessState {
            phase,
            ..HeadlessState::default()
        };
        let cases = vec![
            (
                Phase::Starting,
                WorkerEvent::Ready,
                Phase::Idle,
                vec![Set(Marker::Ready)],
            ),
            (
                Phase::Idle,
                WorkerEvent::TurnStarted,
                Phase::Running,
                vec![Clear(Marker::Waiting)],
            ),
            (
                Phase::Running,
                WorkerEvent::TurnEnded(TurnEnd::Succeeded),
                Phase::Idle,
                vec![Clear(Marker::Blocked)],
            ),
            (
                Phase::Running,
                WorkerEvent::PermissionAsked(content()),
                Phase::Blocked,
                vec![Publish(content())],
            ),
            (
                Phase::Blocked,
                WorkerEvent::PermissionSettled,
                Phase::Running,
                vec![Clear(Marker::Blocked)],
            ),
            (
                Phase::Idle,
                WorkerEvent::Reported,
                Phase::Idle,
                vec![Set(Marker::Reported)],
            ),
            (
                Phase::Running,
                WorkerEvent::Interrupted {
                    id: "w".into(),
                    outcome: Some(true),
                },
                Phase::Running,
                vec![ReplyText(interrupt_reply(
                    "w",
                    Some(InterruptOutcome::Cancelled),
                ))],
            ),
            (
                Phase::Idle,
                WorkerEvent::Closed,
                Phase::Closed,
                vec![
                    Clear(Marker::Ready),
                    Clear(Marker::Blocked),
                    Clear(Marker::Waiting),
                ],
            ),
            (
                Phase::Idle,
                WorkerEvent::Unsupported {
                    feature: Feature::Model,
                    reason: "r".into(),
                },
                Phase::Idle,
                vec![ReplyText("r".into())],
            ),
        ];
        for (start, event, phase, effects) in cases {
            assert_eq!(reduce(&from(start), &event), (from(phase), effects));
        }
    }

    struct Fake {
        caps: Capabilities,
        sent: Vec<WorkerCommand>,
        queued: Vec<WorkerEvent>,
    }

    impl HeadlessWorker for Fake {
        fn capabilities(&self) -> &Capabilities {
            &self.caps
        }
        fn send(&mut self, command: WorkerCommand) -> Result<(), String> {
            self.sent.push(command);
            Ok(())
        }
        fn poll(&mut self) -> Vec<WorkerEvent> {
            std::mem::take(&mut self.queued)
        }
    }

    #[test]
    fn drives_decide_send_poll_reduce() {
        let mut worker = Fake {
            caps: capabilities(HarnessId::Opencode),
            sent: Vec::new(),
            queued: vec![WorkerEvent::TurnStarted],
        };
        let command = decide(worker.capabilities(), WorkerCommand::Prompt("go".into())).unwrap();
        worker.send(command.clone()).unwrap();
        assert_eq!(worker.sent, vec![command]);
        let mut state = HeadlessState::default();
        for event in worker.poll() {
            state = reduce(&state, &event).0;
        }
        assert_eq!(state.phase, Phase::Running);
    }
}
