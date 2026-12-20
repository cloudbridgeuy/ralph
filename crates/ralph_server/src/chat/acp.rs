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
    acp_answer_choice, agy_ask_action, agy_update_turn_usage, AgyAskAction, AgyEvent, AgyStream,
    AgyUsage, Choice, Classes, ClaudePermission, Grants, PermissionMode, StopReason,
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
    Failed { message: String, has_usage: bool },
}

fn finish_failed(
    stream: &mut AgyStream,
    pump: &mut Pump,
    usage: Option<&AgyUsage>,
    message: String,
) -> Ended {
    let has_usage = if let Some(usage) = usage {
        pump.close_thinking();
        for event in stream.events(&AgyEvent::Done {
            stop_reason: StopReason::Other("failed".into()),
            usage: Some(usage),
        }) {
            pump.event(event);
            pump.flush_prose();
        }
        true
    } else {
        false
    };
    Ended::Failed { message, has_usage }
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
        let mut agy_turn_usage: Option<AgyUsage> = None;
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
                    let events = match agy_turn_usage.as_ref() {
                        Some(usage) => stream.events(&AgyEvent::Done {
                            stop_reason: StopReason::Cancelled,
                            usage: Some(usage),
                        }),
                        None => stream.finish(StopReason::Cancelled, None),
                    };
                    for event in events {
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
                        return Ok(finish_failed(
                            &mut stream,
                            pump,
                            agy_turn_usage.as_ref(),
                            format!("{} exited during the turn", self.config.command.program),
                        ));
                    }
                    other => other,
                },
                None => return Err(SubprocessError::Stale),
            };
            match event {
                None => pump.tick_gap(pump.gate_paused()),
                Some(AcpEvent::Update(update)) => {
                    if let Some(usage) = agy_update_turn_usage(&update) {
                        agy_turn_usage = Some(usage);
                    }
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
                            usage: agy_turn_usage.as_ref(),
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
                Some(AcpEvent::Failed(message)) => {
                    return Ok(finish_failed(
                        &mut stream,
                        pump,
                        agy_turn_usage.as_ref(),
                        message,
                    ));
                }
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
            Ended::Failed { message, has_usage } => {
                self.live = None;
                if has_usage {
                    Err(SubprocessError::Failed {
                        message,
                        partial_result: Box::new(pump.finish_events(1)),
                    })
                } else {
                    Err(SubprocessError::OutputCaptureFailed(message))
                }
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

#[cfg(all(test, unix))]
mod usage_tests {
    use super::*;
    use crate::subprocess::recorded;
    use ralph_core::chat_backend::AGY;
    use ralph_core::chat_memory::{usage_record, CallSite, Trigger};
    use ralph_core::turn_event::{TurnEvent, TurnSink};
    use serde_json::{json, Value};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Quiet;

    impl TurnSink for Quiet {
        fn emit(&self, _event: TurnEvent) {}
    }

    fn test_config() -> SpinnerSubprocessConfig {
        SpinnerSubprocessConfig {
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
        }
    }

    fn send(writer: &mut UnixStream, frame: Value) {
        let _ = writeln!(writer, "{frame}");
        let _ = writer.flush();
    }

    fn handshake(reader: &mut BufReader<UnixStream>, writer: &mut UnixStream) {
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            let Ok(req) = serde_json::from_str::<Value>(line.trim()) else {
                break;
            };
            let id = req["id"].clone();
            match req["method"].as_str() {
                Some("initialize") => send(
                    writer,
                    json!({"jsonrpc": "2.0", "id": id, "result": {"protocolVersion": 1}}),
                ),
                Some("session/new") => {
                    send(
                        writer,
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "sessionId": "s1",
                                "models": {
                                    "currentModelId": "gemini-4-neon-high",
                                    "availableModels": [{"modelId": "gemini-4-neon-high", "name": "High"}]
                                },
                                "modes": {
                                    "currentModeId": "default",
                                    "availableModes": [{"id": "default", "name": "Default"}]
                                },
                                "configOptions": [
                                    {"id": "model", "name": "Model", "type": "select", "currentValue": "gemini-4-neon", "options": [{"value": "gemini-4-neon", "name": "Neon"}]},
                                    {"id": "thought_level", "name": "Thinking", "type": "select", "currentValue": "high", "options": [{"value": "high", "name": "High"}]}
                                ]
                            }
                        }),
                    );
                    return;
                }
                _ => send(writer, json!({"jsonrpc": "2.0", "id": id, "result": {}})),
            }
            line.clear();
        }
    }

    fn usage_update_frame(turn_usage: Value) -> Value {
        json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s1",
                "update": {
                    "sessionUpdate": "usage_update",
                    "used": 174705,
                    "size": 1048576,
                    "_meta": {"antigravity": {"turnUsage": turn_usage}}
                }
            }
        })
    }

    fn ledger_row(result: &Result<StreamingSubprocessResult, SubprocessError>) -> Option<Value> {
        let turn = recorded(result)?;
        let row = usage_record(
            CallSite::Turn {
                trigger: Trigger::User,
            },
            "2026-12-20T00:00:00Z".into(),
            &turn.stream_result.costs,
            &turn.stream_result.metadata,
            &AGY,
        )?;
        serde_json::to_value(row).ok()
    }

    #[test]
    fn agy_chat_normal_and_tool_only_turns_keep_model_and_reasoning() {
        let (client_sock, server_sock) = UnixStream::pair().unwrap();
        let hangup = client_sock.try_clone().unwrap();
        let alive = Arc::new(AtomicBool::new(true));
        let server = std::thread::spawn(move || {
            let mut writer = server_sock.try_clone().unwrap();
            let mut reader = BufReader::new(server_sock);
            handshake(&mut reader, &mut writer);
            let mut line = String::new();
            let mut turn = 0usize;
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                let req: Value = serde_json::from_str(line.trim()).unwrap();
                if req["method"] == "session/prompt" {
                    turn += 1;
                    let id = req["id"].clone();
                    match turn {
                        1 => {
                            send(
                                &mut writer,
                                json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ok"}}}}),
                            );
                            send(
                                &mut writer,
                                json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn","usage":{"inputTokens":29449,"outputTokens":5147,"cachedReadTokens":1404901,"cachedWriteTokens":0,"thoughtTokens":3084,"totalTokens":1439497}}}),
                            );
                        }
                        2 => {
                            send(
                                &mut writer,
                                json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"tool_call","toolCallId":"c1","name":"read_file","rawInput":{"Path":"a.rs"}}}}),
                            );
                            send(
                                &mut writer,
                                json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"completed","rawOutput":{"output":"fn main() {}"}}}}),
                            );
                            send(
                                &mut writer,
                                json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn","usage":{"inputTokens":222717,"outputTokens":2787,"cachedReadTokens":1445516,"cachedWriteTokens":0,"thoughtTokens":857,"totalTokens":1671020}}}),
                            );
                        }
                        _ => {
                            send(
                                &mut writer,
                                json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}}),
                            );
                        }
                    }
                } else if req["method"] == "session/close" {
                    send(
                        &mut writer,
                        json!({"jsonrpc":"2.0","id":req["id"],"result":{}}),
                    );
                    break;
                }
                line.clear();
            }
        });
        let live = AcpLive::open_agy_unix(client_sock, alive).unwrap();
        let mut session = AcpChatSession::new(Some(live), test_config(), PermissionMode::Ask);
        let cancel = CancelToken::default();

        let row1 = ledger_row(&session.turn("hello", &cancel)).expect("normal turn row");
        assert_eq!(row1["model"], "gemini-4-neon-high");
        assert_eq!(row1["input_tokens"], 29449);
        assert_eq!(row1["output_tokens"], 5147);
        assert_eq!(row1["cache_read_input_tokens"], 1404901);
        assert_eq!(row1["reasoning_tokens"], 3084);

        let row2 = ledger_row(&session.turn("tools only", &cancel)).expect("tool-only turn row");
        assert_eq!(row2["model"], "gemini-4-neon-high");
        assert_eq!(row2["input_tokens"], 222717);
        assert_eq!(row2["reasoning_tokens"], 857);

        let row3 = ledger_row(&session.turn("quota empty", &cancel));
        assert!(row3.is_none(), "empty quota response must write no row");

        session.discard();
        hangup.shutdown(std::net::Shutdown::Both).ok();
        server.join().ok();
    }

    #[test]
    fn agy_chat_cancel_kill_and_missing_response_usage_keep_streamed_turn_usage() {
        let (client_sock, server_sock) = UnixStream::pair().unwrap();
        let hangup = client_sock.try_clone().unwrap();
        let alive = Arc::new(AtomicBool::new(true));
        let server = std::thread::spawn(move || {
            let mut writer = server_sock.try_clone().unwrap();
            let mut reader = BufReader::new(server_sock);
            handshake(&mut reader, &mut writer);
            let mut line = String::new();
            let mut turn = 0usize;
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                let req: Value = serde_json::from_str(line.trim()).unwrap();
                if req["method"] == "session/prompt" {
                    turn += 1;
                    let id = req["id"].clone();
                    if turn == 1 {
                        send(
                            &mut writer,
                            usage_update_frame(json!({
                                "inputTokens": 108782,
                                "outputTokens": 2985,
                                "cachedReadTokens": 537551,
                                "cachedWriteTokens": 0,
                                "thoughtTokens": 1462,
                                "totalTokens": 649318
                            })),
                        );
                        send(
                            &mut writer,
                            json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"cancelled"}}),
                        );
                    } else {
                        send(
                            &mut writer,
                            usage_update_frame(json!({
                                "inputTokens": 114195,
                                "outputTokens": 21863,
                                "cachedReadTokens": 7396233,
                                "cachedWriteTokens": 0,
                                "thoughtTokens": 12821,
                                "totalTokens": 7532291
                            })),
                        );
                        // Ignore session/cancel so AcpChatSession hits CancelStep::Kill after CANCEL_GRACE.
                    }
                } else if req["method"] == "session/close" {
                    send(
                        &mut writer,
                        json!({"jsonrpc":"2.0","id":req["id"],"result":{}}),
                    );
                    break;
                }
                line.clear();
            }
        });
        let live = AcpLive::open_agy_unix(client_sock, alive).unwrap();
        let mut session = AcpChatSession::new(Some(live), test_config(), PermissionMode::Ask);

        let no_usage_row = ledger_row(&session.turn("cancelled no usage", &CancelToken::default()))
            .expect("missing PromptResponse usage must fall back to streamed turnUsage");
        assert_eq!(no_usage_row["model"], "gemini-4-neon-high");
        assert_eq!(no_usage_row["input_tokens"], 108782);
        assert_eq!(no_usage_row["output_tokens"], 2985);
        assert_eq!(no_usage_row["cache_read_input_tokens"], 537551);
        assert_eq!(no_usage_row["reasoning_tokens"], 1462);

        let cancel = CancelToken::default();
        let trigger = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            trigger.cancel();
        });
        let killed_row = ledger_row(&session.turn("cancel kill", &cancel))
            .expect("cancel kill after grace must keep streamed turnUsage");
        assert_eq!(killed_row["model"], "gemini-4-neon-high");
        assert_eq!(killed_row["input_tokens"], 114195);
        assert_eq!(killed_row["output_tokens"], 21863);
        assert_eq!(killed_row["cache_read_input_tokens"], 7396233);
        assert_eq!(killed_row["reasoning_tokens"], 12821);

        session.discard();
        hangup.shutdown(std::net::Shutdown::Both).ok();
        server.join().ok();
    }

    #[test]
    fn agy_chat_mid_turn_rpc_error_and_exit_keep_streamed_turn_usage() {
        for mode in ["rpc_error", "exit_mid_turn"] {
            let (client_sock, server_sock) = UnixStream::pair().unwrap();
            let alive = Arc::new(AtomicBool::new(true));
            let server_alive = Arc::clone(&alive);
            let server = std::thread::spawn(move || {
                let mut writer = server_sock.try_clone().unwrap();
                let mut reader = BufReader::new(server_sock);
                handshake(&mut reader, &mut writer);
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 0 {
                    let req: Value = serde_json::from_str(line.trim()).unwrap();
                    if req["method"] == "session/prompt" {
                        send(
                            &mut writer,
                            usage_update_frame(json!({
                                "inputTokens": 11231,
                                "outputTokens": 987,
                                "cachedReadTokens": 0,
                                "cachedWriteTokens": 0,
                                "thoughtTokens": 796,
                                "totalTokens": 12218
                            })),
                        );
                        if mode == "rpc_error" {
                            send(
                                &mut writer,
                                json!({
                                    "jsonrpc": "2.0",
                                    "id": req["id"],
                                    "error": {"code": -32000, "message": "upstream failed"}
                                }),
                            );
                        } else {
                            std::thread::sleep(Duration::from_millis(150));
                            server_alive.store(false, Ordering::SeqCst);
                        }
                        break;
                    }
                    line.clear();
                }
            });
            let live = AcpLive::open_agy_unix(client_sock, alive).unwrap();
            let mut session = AcpChatSession::new(Some(live), test_config(), PermissionMode::Ask);
            let result = session.turn("fail mid-turn", &CancelToken::default());
            assert!(result.is_err(), "{mode} should still return Err");
            let row = ledger_row(&result)
                .unwrap_or_else(|| panic!("{mode} must preserve streamed turnUsage row"));
            assert_eq!(row["model"], "gemini-4-neon-high");
            assert_eq!(row["input_tokens"], 11231);
            assert_eq!(row["output_tokens"], 987);
            assert_eq!(row["reasoning_tokens"], 796);
            session.discard();
            server.join().ok();
        }
    }
}
