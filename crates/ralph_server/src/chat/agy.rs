use crate::acp_worker::live::{AcpLive, AcpOpen, LiveLaunch, PermissionPolicy};
use crate::chat::acp::AcpChatSession;
use crate::chat::backend::{ChatBackend, ChatLaunch, ChatSession, TurnIo};
use crate::chat::skills::write_agy_addons;
use crate::subprocess::{
    Invocation, SpinnerSubprocessConfig, StreamingSubprocessResult, SubprocessError,
};
use agent_client_protocol::schema::v1::McpServer;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_backend::{Caps, AGY};
use ralph_core::chat_memory::AgyNapError;
use ralph_core::chat_skills::{agy_add_dirs, ChatSkill};
use ralph_core::chat_tools::ToolPolicy;
use ralph_core::claude_md::append_claude_md;
use ralph_core::sanitize::strip_controls;
use ralph_core::stream::blocks::{extract_response_text, VerboseToolsConfig};
use ralph_core::worker::{agy_notice, AgyLaunchMode};
use serde_json::{json, Value};
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub struct AgySlot {
    pub cwd: PathBuf,
    pub files_dir: PathBuf,
    pub skills: Vec<ChatSkill>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub launch_mode: AgyLaunchMode,
    pub servers: Vec<McpServer>,
    pub policy: ToolPolicy,
    pub claude_md: String,
}

pub struct AgySession {
    session: AcpChatSession,
    opening: Option<String>,
}

fn opening_prompt(system: &str, prompt: &str) -> String {
    format!("{system}\n\n{prompt}")
}

fn next_prompt(opening: &mut Option<String>, prompt: &str) -> String {
    match opening.take() {
        Some(system) => opening_prompt(&system, prompt),
        None => prompt.to_string(),
    }
}

fn env_entries(entry: &Value) -> Vec<Value> {
    entry["env"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, value)| json!({"name": name, "value": value.as_str().unwrap_or_default()}))
        .collect()
}

pub fn acp_servers(mcp_config: &Value) -> Result<Vec<McpServer>, String> {
    mcp_config["mcpServers"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, entry)| entry["command"].is_string())
        .map(|(name, entry)| {
            let args = entry["args"].as_array().cloned().unwrap_or_default();
            serde_json::from_value(json!({
                "name": name,
                "command": entry["command"],
                "args": args,
                "env": env_entries(entry),
            }))
            .map_err(|error| format!("could not build the MCP server {name}: {error}"))
        })
        .collect()
}

fn notice_failure(text: &str) -> Option<String> {
    agy_notice(text).map(|notice| AgyNapError::Notice(notice).to_string())
}

fn settled(mut result: StreamingSubprocessResult) -> StreamingSubprocessResult {
    let text = extract_response_text(&result.stream_result.output_blocks).unwrap_or_default();
    if let Some(message) = notice_failure(&text) {
        result.exit_code = 1;
        result.stderr = message;
    }
    result
}

impl ChatBackend for AgySlot {
    fn capabilities(&self) -> Caps {
        AGY
    }

    fn spawn(
        &self,
        launch: &ChatLaunch,
        io: &TurnIo,
    ) -> Result<Box<dyn ChatSession>, SubprocessError> {
        let addons = write_agy_addons(&self.files_dir, &self.skills)?;
        let store_dir = std::path::absolute(launch.store_dir)
            .unwrap_or_else(|_| launch.store_dir.to_path_buf());
        let addons = std::path::absolute(&addons).unwrap_or(addons);
        let add_dirs = agy_add_dirs(&store_dir, &addons, &self.skills);
        let live = AcpLive::open(LiveLaunch::Agy(AcpOpen {
            cwd: &self.cwd,
            add_dirs,
            servers: self.servers.clone(),
            model: self.model.as_deref(),
            effort: self.effort.as_deref(),
            launch: self.launch_mode,
            policy: PermissionPolicy::Chat(self.policy.clone()),
        }))
        .map_err(|message| SubprocessError::SpawnFailed(io::Error::other(message)))?;
        Ok(Box::new(AgySession {
            opening: Some(append_claude_md(
                &strip_controls(launch.system),
                &self.claude_md,
            )),
            session: AcpChatSession::new(
                Some(live),
                SpinnerSubprocessConfig {
                    command: Invocation {
                        program: "agy",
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
                },
                self.launch_mode.process_permissions(),
            ),
        }))
    }
}

impl ChatSession for AgySession {
    fn turn(
        &mut self,
        prompt: &str,
        cancel: &CancelToken,
    ) -> Result<StreamingSubprocessResult, SubprocessError> {
        let text = next_prompt(&mut self.opening, prompt);
        self.session.turn(&text, cancel).map(|result| {
            if result.exit_code == 0 {
                settled(result)
            } else {
                result
            }
        })
    }

    fn ping(
        &mut self,
        prompt: &str,
        timeout: Duration,
    ) -> Result<StreamingSubprocessResult, SubprocessError> {
        self.session.ping(prompt, timeout)
    }

    fn is_alive(&mut self) -> bool {
        self.session.is_alive()
    }

    fn discard(&mut self) {
        self.session.discard();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::acp::{
        answer_asks, cancel_step, ApprovalGate, CancelStep, PendingAsk, CANCEL_GRACE,
    };
    use crate::subprocess::OutputGate;
    use crate::subprocess::{Display, Pump};
    use agent_client_protocol::schema::v1::McpServer;
    use ralph_core::chat_tools::{chat_tool_policy, tool_verdict, ToolVerdict};
    use ralph_core::retry::{classify, FailureInput, FailureKind};
    use ralph_core::turn_event::{TurnEvent, TurnSink};
    use ralph_core::worker::{
        claude_tool_name, Choice, Classes, ClaudePermission, Grants, PermissionMode, StopReason,
    };
    use ralph_core::worker::{AgyEvent, AgyStream};
    use std::path::Path;

    struct Quiet;

    impl TurnSink for Quiet {
        fn emit(&self, _event: TurnEvent) {}
    }

    fn stdio(server: &McpServer) -> (&str, &Path, &[String], Vec<(&str, &str)>) {
        let McpServer::Stdio(stdio) = server else {
            panic!("not stdio")
        };
        (
            &stdio.name,
            &stdio.command,
            &stdio.args,
            stdio
                .env
                .iter()
                .map(|var| (var.name.as_str(), var.value.as_str()))
                .collect(),
        )
    }

    fn verdict(policy: &ToolPolicy, acp_name: &str) -> ToolVerdict {
        tool_verdict(policy, &claude_tool_name(acp_name))
    }

    fn replied(text: &str) -> StreamingSubprocessResult {
        let config = SpinnerSubprocessConfig {
            command: Invocation {
                program: "agy",
                args: Vec::new(),
                env: Vec::new(),
                cwd: None,
            },
            timeout_secs: None,
            verbose_tools: VerboseToolsConfig::new(),
            show_tools: false,
            terminated: || false,
            sink: Arc::new(Quiet),
            gate: None,
            interrupt: None,
            stdin: None,
        };
        let mut pump = Pump::start(&config, Display::Silent);
        let mut stream = AgyStream::default();
        for event in stream.events(&AgyEvent::Update(
            &json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}),
        )) {
            pump.event(event);
        }
        for event in stream.events(&AgyEvent::Done {
            stop_reason: StopReason::EndTurn,
            usage: None,
        }) {
            pump.event(event);
        }
        settled(pump.finish_events(0))
    }

    fn outcome_kind(message: &str) -> FailureKind {
        classify(&FailureInput {
            timed_out: false,
            exit_code: 1,
            text: message,
        })
    }

    #[test]
    fn shared_session_reports_stale() {
        let config = SpinnerSubprocessConfig {
            command: Invocation {
                program: "fx",
                args: Vec::new(),
                env: Vec::new(),
                cwd: None,
            },
            timeout_secs: None,
            verbose_tools: VerboseToolsConfig::new(),
            show_tools: false,
            terminated: || false,
            sink: Arc::new(Quiet),
            gate: None,
            interrupt: None,
            stdin: None,
        };
        let mut session = AcpChatSession::new(None, config, PermissionMode::Ask);
        assert!(session.turn("hello", &CancelToken::default()).is_err());
    }

    #[test]
    fn shared_approval_denies_without_a_client() {
        use crate::chat::acp::ApprovalGate;
        use futures::channel::oneshot;
        use ralph_core::worker::BlockedContent;

        let mut gate = ApprovalGate::new(PermissionMode::Ask);
        let ask = ClaudePermission {
            content: BlockedContent {
                request_id: String::new(),
                tool: "run_command".into(),
                summary: "git status".into(),
                options: Vec::new(),
                pending: Vec::new(),
            },
            input: json!({}),
        };
        let (sender, mut receiver) = oneshot::channel();
        gate.handle(None, ask, sender, false);
        assert_eq!(receiver.try_recv().unwrap(), Some(Choice::Deny));
    }

    #[test]
    fn cancellation_denies_a_pending_approval() {
        use futures::channel::oneshot;
        use ralph_core::worker::BlockedContent;

        let gate = OutputGate::new();
        gate.listen(true);
        gate.pause();
        let mut approvals = ApprovalGate::new(PermissionMode::Ask);
        let ask = ClaudePermission {
            content: BlockedContent {
                request_id: String::new(),
                tool: "run_command".into(),
                summary: "git status".into(),
                options: Vec::new(),
                pending: Vec::new(),
            },
            input: json!({}),
        };
        let (sender, mut receiver) = oneshot::channel();
        approvals.handle(Some(&gate), ask, sender, false);
        gate.cancel_permission(None);
        approvals.answer(Some(&gate), true);
        assert_eq!(receiver.try_recv().unwrap(), Some(Choice::Deny));
    }

    #[test]
    fn opening_prompt_puts_the_system_before_the_prompt() {
        let text = opening_prompt("rules", "hello");
        assert!(text.starts_with("rules"));
        assert!(text.ends_with("hello"));
        assert!(text.find("rules") < text.find("hello"));
    }

    #[test]
    fn the_system_goes_out_once_on_the_first_turn_only() {
        let mut opening = Some("rules".to_string());
        let first = next_prompt(&mut opening, "one");
        let second = next_prompt(&mut opening, "two");
        assert!(first.contains("rules") && first.contains("one"));
        assert_eq!(second, "two");
    }

    #[test]
    fn chat_mcp_keeps_its_store_and_socket_args_and_an_empty_env() {
        let config = json!({"mcpServers": {"ralph-chat": {
            "command": "/bin/ralph",
            "args": ["chat-mcp", "--store", "/s", "--socket", "/k"]
        }}});
        let servers = acp_servers(&config).unwrap();
        let (name, command, args, env) = stdio(&servers[0]);
        assert_eq!(name, "ralph-chat");
        assert_eq!(command, Path::new("/bin/ralph"));
        assert_eq!(args, ["chat-mcp", "--store", "/s", "--socket", "/k"]);
        assert!(env.is_empty());
    }

    #[test]
    fn an_imported_server_keeps_its_own_env_and_remote_ones_are_skipped() {
        let config = json!({"mcpServers": {
            "linear": {"command": "npx", "args": ["linear"], "env": {"TOKEN": "t"}},
            "web": {"type": "http", "url": "https://x"}
        }});
        let servers = acp_servers(&config).unwrap();
        assert_eq!(servers.len(), 1);
        let (name, _, _, env) = stdio(&servers[0]);
        assert_eq!(name, "linear");
        assert_eq!(env, [("TOKEN", "t")]);
    }

    #[test]
    fn a_chat_server_tool_is_allowed_and_run_command_asks() {
        let policy = chat_tool_policy(["ralph-chat"]);
        assert_eq!(
            verdict(&policy, "mcp_ralph-chat_report"),
            ToolVerdict::Allow
        );
        assert_eq!(verdict(&policy, "run_command"), ToolVerdict::Ask);
    }

    #[test]
    fn a_server_name_with_an_underscore_splits_at_the_first_one() {
        let policy = chat_tool_policy(["my_server"]);
        assert_eq!(verdict(&policy, "mcp_my_server_tool"), ToolVerdict::Ask);
        let policy = chat_tool_policy(["my"]);
        assert_eq!(verdict(&policy, "mcp_my_server_tool"), ToolVerdict::Allow);
    }

    #[test]
    fn a_quota_notice_fails_without_a_retry() {
        let message = notice_failure("\n⚠ Individual quota reached. Resets in 1h0m0s.\n").unwrap();
        assert_eq!(message, "agy quota reached; resets in 1h0m0s");
        assert_eq!(outcome_kind(&message), FailureKind::Refusal);
    }

    #[test]
    fn an_api_error_notice_is_an_outage_to_retry() {
        let message = notice_failure("⚠ API error (attempt 1): timed out").unwrap();
        assert_eq!(outcome_kind(&message), FailureKind::Outage);
    }

    #[test]
    fn an_auth_or_unknown_notice_fails_without_a_retry() {
        let message = notice_failure("⚠ Authentication required").unwrap();
        assert_eq!(message, "agy replied with a warning notice");
        assert_eq!(outcome_kind(&message), FailureKind::Refusal);
        assert_eq!(notice_failure("plain reply"), None);
    }

    #[test]
    fn a_finished_turn_exits_zero_with_no_cost() {
        let done = replied("hi");
        assert_eq!(done.exit_code, 0);
        assert_eq!(done.stderr, "");
        assert_eq!(done.stream_result.costs.cost_usd, None);
    }

    #[test]
    fn a_notice_reply_becomes_a_failed_run() {
        let done = replied("⚠ Individual quota reached.");
        assert_eq!(done.exit_code, 1);
        assert_eq!(done.stderr, "agy quota reached");
    }

    #[test]
    fn cancel_sends_once_then_waits_then_kills_after_the_grace() {
        assert_eq!(cancel_step(false, None), CancelStep::Idle);
        assert_eq!(cancel_step(true, None), CancelStep::Send);
        assert_eq!(cancel_step(true, Some(Duration::ZERO)), CancelStep::Wait);
        assert_eq!(cancel_step(true, Some(CANCEL_GRACE)), CancelStep::Kill);
    }

    #[test]
    fn answer_asks_forwards_allow_always_for_plain_tools_and_allow_once_for_mcptools() {
        use futures::channel::oneshot;
        use ralph_core::worker::{BlockedContent, ClaudePermission};
        let gate = OutputGate::new();
        gate.listen(true);
        gate.pause();
        let make_ask = |id: &str, tool: &str| ClaudePermission {
            content: BlockedContent {
                request_id: id.into(),
                tool: tool.into(),
                summary: tool.into(),
                options: Vec::new(),
                pending: Vec::new(),
            },
            input: json!({}),
        };
        let writes = Classes {
            writes: true,
            spend: false,
        };
        assert!(gate.request_permission(make_ask("acp-1", "run_command"), Classes::default()));
        assert!(gate.request_permission(make_ask("acp-2", "mcp_mcptools_execute"), writes));
        let (tx1, mut rx1) = oneshot::channel();
        let (tx2, mut rx2) = oneshot::channel();
        let mut pending = vec![
            PendingAsk {
                id: "acp-1".into(),
                missing: Classes::default(),
                sender: tx1,
            },
            PendingAsk {
                id: "acp-2".into(),
                missing: writes,
                sender: tx2,
            },
        ];
        assert!(gate.answer_oldest(Choice::AllowAlways).is_some());
        assert!(gate.answer_oldest(Choice::AllowAlways).is_some());
        answer_asks(Some(&gate), &mut pending, false);
        assert!(pending.is_empty());
        assert_eq!(rx1.try_recv().unwrap(), Some(Choice::AllowAlways));
        assert_eq!(rx2.try_recv().unwrap(), Some(Choice::AllowOnce));
        assert!(gate.grants().writes);
    }

    #[test]
    fn serve_pushing_gate_with_no_client_still_denies_in_ask_mode() {
        use futures::channel::oneshot;
        use ralph_core::worker::{BlockedContent, PermissionOption};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let run_case = |permissions: PermissionMode| -> (Choice, usize) {
            let pushes = Arc::new(AtomicUsize::new(0));
            let count = Arc::clone(&pushes);
            let gate = Arc::new(OutputGate::pushing(
                Grants::for_mode(permissions),
                Arc::new(move |_| {
                    count.fetch_add(1, Ordering::SeqCst);
                    false
                }),
            ));
            let mut approvals = ApprovalGate::new(permissions);
            let ask = ClaudePermission {
                content: BlockedContent {
                    request_id: String::new(),
                    tool: "run_command".into(),
                    summary: "git status".into(),
                    options: vec![
                        PermissionOption {
                            option_id: "allow".into(),
                            name: "Allow".into(),
                            kind: "allow_once".into(),
                        },
                        PermissionOption {
                            option_id: "deny".into(),
                            name: "Deny".into(),
                            kind: "reject_once".into(),
                        },
                    ],
                    pending: Vec::new(),
                },
                input: json!({"CommandLine": "git status"}),
            };
            let (tx, mut rx) = oneshot::channel();
            approvals.handle(Some(&gate), ask, tx, false);
            (
                rx.try_recv().unwrap().unwrap(),
                pushes.load(Ordering::SeqCst),
            )
        };

        assert_eq!(run_case(PermissionMode::Ask), (Choice::Deny, 1));
        assert_eq!(run_case(PermissionMode::Yolo), (Choice::AllowOnce, 0));
    }
}
