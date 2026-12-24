mod fx;

use super::permissions::{respond_cancelled, respond_selected, RawPermissionRequest};
use super::*;
use crate::chat::fx::FxChatMcp;
use crate::config::FxChat;
use agent_client_protocol::schema::v1::PromptResponse;
use agent_client_protocol::JsonRpcNotification;
use ralph_core::chat_tools::{tool_verdict, ToolPolicy, ToolRule, ToolVerdict};
use ralph_core::stream::Usage;
use ralph_core::worker::AgyUsage;
use ralph_core::worker::{
    claude_tool_name, refusal, AgyLaunchMode, Choice, ClaudePermission, PermissionOption,
    StopReason,
};
use serde::Deserialize;
use serde_json::Value;

pub type AnswerSender = oneshot::Sender<Choice>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionPolicy {
    RejectAll,
    Chat(ToolPolicy),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    Select(String),
    Ask(ClaudePermission),
}

pub enum TurnUsage {
    Agy(AgyUsage),
    Fx(Result<Usage, String>),
}

pub enum AcpEvent {
    Update(Value),
    Ask(ClaudePermission, AnswerSender),
    Done {
        stop_reason: StopReason,
        usage: Option<TurnUsage>,
    },
    Failed(String),
}

pub struct AcpOpen<'a> {
    pub cwd: &'a Path,
    pub add_dirs: Vec<PathBuf>,
    pub servers: Vec<McpServer>,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub launch: AgyLaunchMode,
    pub policy: PermissionPolicy,
}

mod system_prompt {
    #[derive(serde::Serialize)]
    #[serde(transparent)]
    pub struct SystemPrompt(Box<str>);

    #[derive(Debug, thiserror::Error)]
    pub enum SystemPromptError {
        #[error("system prompt must not be blank")]
        Blank,
        #[error("system prompt is {bytes} bytes. Maximum is 65,536 bytes")]
        TooLarge { bytes: usize },
    }

    impl TryFrom<String> for SystemPrompt {
        type Error = SystemPromptError;

        fn try_from(raw: String) -> Result<Self, Self::Error> {
            let text = ralph_core::sanitize::strip_controls(&raw);
            match text.len() {
                _ if text.trim().is_empty() => Err(SystemPromptError::Blank),
                bytes if bytes > 64 * 1024 => Err(SystemPromptError::TooLarge { bytes }),
                _ => Ok(Self(text.into_owned().into_boxed_str())),
            }
        }
    }
}

pub use system_prompt::SystemPrompt;

pub enum LiveLaunch<'a> {
    Agy(AcpOpen<'a>),
    Fx {
        cwd: &'a Path,
        selection: &'a FxChat,
        system: SystemPrompt,
        mcp: FxChatMcp,
    },
}

enum LiveOpening {
    Agy(Box<Opening>),
    Fx(fx::FxOpening),
}

enum LiveObserver {
    Agy(agy_settings::Updates),
    Fx,
}

impl LiveLaunch<'_> {
    fn prepare(self) -> (std::process::Command, LiveOpening, PermissionPolicy) {
        match self {
            Self::Fx {
                cwd,
                selection,
                system,
                mcp,
            } => {
                let mut command = std::process::Command::new("fx");
                command
                    .args([
                        "acp",
                        "--provider",
                        selection.provider.as_str(),
                        "--model",
                        selection.model.as_str(),
                        "--effort",
                        selection.effort.as_str(),
                        "--ask",
                    ])
                    .current_dir(cwd);
                let policy = PermissionPolicy::Chat(mcp.policy());
                (
                    command,
                    LiveOpening::Fx(fx::FxOpening {
                        cwd: cwd.to_path_buf(),
                        model: selection.model.as_str().to_string(),
                        system,
                        mcp,
                    }),
                    policy,
                )
            }
            Self::Agy(open) => {
                let process_mode = open.launch.process_permissions();
                let mut command = agy_settings::command_with_dirs(
                    AGY_AGENT.command,
                    process_mode,
                    &open.add_dirs,
                );
                command.current_dir(open.cwd);
                let opening = Opening {
                    agent: AGY_AGENT,
                    launch: Launch::Fresh,
                    cwd: open.cwd.to_path_buf(),
                    servers: open.servers,
                    worker_id: "live".to_string(),
                    model: open.model.map(str::to_string),
                    permission_mode: process_mode,
                    session_mode: open.launch.session_mode(),
                    effort: open.effort.map(str::to_string),
                    updates: Arc::new(Mutex::new(None)),
                    inbox: PathBuf::new(),
                    scheduled: false,
                };
                (command, LiveOpening::Agy(Box::new(opening)), open.policy)
            }
        }
    }
}

impl LiveOpening {
    fn observer(&self) -> LiveObserver {
        match self {
            Self::Agy(opening) => LiveObserver::Agy(Arc::clone(&opening.updates)),
            Self::Fx(_) => LiveObserver::Fx,
        }
    }

    async fn open(&self, connection: &ConnectionTo<Agent>) -> Result<(SessionId, String), String> {
        match self {
            Self::Fx(opening) => fx::open(connection, opening).await,
            Self::Agy(opening) => match initialize(connection, &opening.agent).await {
                Ok(Ok(_)) => agy_settings::open(connection, opening)
                    .await
                    .map(|(session, selection)| (session, selection.model)),
                Ok(Err(message)) => Err(message),
                Err(error) => Err(format!("ACP initialize failed: {error}")),
            },
        }
    }

    async fn prompt(
        &self,
        connection: &ConnectionTo<Agent>,
        session: &SessionId,
        text: String,
    ) -> AcpEvent {
        match self {
            Self::Agy(_) => finished(
                connection
                    .send_request(PromptRequest::new(session.clone(), vec![text.into()]))
                    .block_task()
                    .await,
            ),
            Self::Fx(_) => fx::prompt(connection, session, text).await,
        }
    }
}

impl LiveObserver {
    fn route(&self, notification: RawUpdate) -> Option<AcpEvent> {
        match self {
            Self::Agy(updates) => {
                agy_settings::observe(updates, &notification.session_id.0, &notification.update);
            }
            Self::Fx => {
                if matches!(
                    FxUpdateEnvelope::deserialize(&notification.update),
                    Ok(FxUpdateEnvelope {
                        session_update: FxUpdateKind::Notice
                    })
                ) {
                    return None;
                }
            }
        }
        Some(AcpEvent::Update(notification.update))
    }
}

enum Command {
    Prompt(String),
    Cancel,
    Close,
}

pub struct AcpLive {
    child: Option<Child>,
    #[cfg(test)]
    alive: Option<Arc<AtomicBool>>,
    commands: queue::UnboundedSender<Command>,
    events: mpsc::Receiver<AcpEvent>,
    model: String,
}

fn option_of_kind<'a>(options: &'a [PermissionOption], kind: &str) -> Option<&'a PermissionOption> {
    options.iter().find(|option| option.kind == kind)
}

pub fn decide(policy: &PermissionPolicy, request: &Value) -> Option<Decision> {
    let mut content = permission_content(request);
    match policy {
        PermissionPolicy::RejectAll => refusal(&content)
            .option_id()
            .map(|option| Decision::Select(option.to_string())),
        PermissionPolicy::Chat(tools) => {
            let ambiguous = tools.allow.iter().chain(&tools.ask).any(|rule| match rule {
                ToolRule::Server(server) if server.contains('_') => content
                    .tool
                    .strip_prefix(&format!("mcp_{server}_"))
                    .is_some_and(|tool| !tool.is_empty()),
                _ => false,
            });
            let allowed = !ambiguous
                && tool_verdict(tools, &claude_tool_name(&content.tool)) == ToolVerdict::Allow;
            if ambiguous {
                content.tool = format!("ambiguous MCP tool {}", content.tool);
            }
            let allow_once = option_of_kind(&content.options, "allow_once").filter(|_| allowed);
            Some(match allow_once {
                Some(option) => Decision::Select(option.option_id.clone()),
                None => Decision::Ask(ClaudePermission {
                    input: request["toolCall"]["rawInput"].clone(),
                    content,
                }),
            })
        }
    }
}

fn option_for(choice: Choice, options: &[PermissionOption]) -> Option<String> {
    let kinds: &[&str] = match choice {
        Choice::AllowOnce => &["allow_once"],
        Choice::AllowAlways => &["allow_always", "allow_once"],
        Choice::Deny => &["reject_once"],
    };
    kinds
        .iter()
        .find_map(|kind| option_of_kind(options, kind))
        .map(|option| option.option_id.clone())
}

#[derive(Debug, Clone, serde::Serialize, Deserialize, JsonRpcNotification)]
#[serde(rename_all = "camelCase")]
#[notification(method = "session/update")]
struct RawUpdate {
    #[serde(default = "empty_id", deserialize_with = "read_id")]
    session_id: SessionId,
    #[serde(default)]
    update: Value,
}

fn empty_id() -> SessionId {
    SessionId::new("")
}

fn read_id<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<SessionId, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::String(id) => SessionId::new(id),
        _ => empty_id(),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FxUpdateEnvelope {
    session_update: FxUpdateKind,
}

#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "snake_case")]
enum FxUpdateKind {
    Notice,
    #[serde(other)]
    Other,
}

fn answer(
    policy: &PermissionPolicy,
    request: &RawPermissionRequest,
    responder: Responder<RequestPermissionResponse>,
    events: &mpsc::Sender<AcpEvent>,
    connection: &ConnectionTo<Agent>,
) {
    match decide(policy, &request.0) {
        Some(Decision::Select(option_id)) => respond_selected(responder, option_id),
        Some(Decision::Ask(ask)) => {
            let options = ask.content.options.clone();
            let (sender, receiver) = oneshot::channel();
            events.send(AcpEvent::Ask(ask, sender)).ok();
            let waiting = async move {
                match receiver
                    .await
                    .ok()
                    .and_then(|choice| option_for(choice, &options))
                {
                    Some(option_id) => respond_selected(responder, option_id),
                    None => respond_cancelled(responder),
                }
                Ok(())
            };
            if connection.spawn(waiting).is_err() {
                events
                    .send(AcpEvent::Failed("ACP connection is closed".to_string()))
                    .ok();
            }
        }
        None => respond_cancelled(responder),
    }
}

async fn prompt(
    connection: &ConnectionTo<Agent>,
    session: &SessionId,
    opening: &LiveOpening,
    text: String,
    commands: &mut queue::UnboundedReceiver<Command>,
) -> Option<AcpEvent> {
    let request = opening.prompt(connection, session, text).fuse();
    futures::pin_mut!(request);
    loop {
        select! {
            response = request => return Some(response),
            command = commands.next() => match command {
                Some(Command::Cancel) => {
                    connection.send_notification(CancelNotification::new(session.clone())).ok();
                }
                Some(Command::Prompt(_)) => {}
                Some(Command::Close) | None => return None,
            },
        }
    }
}

fn finished(response: Result<PromptResponse, agent_client_protocol::Error>) -> AcpEvent {
    match response {
        Ok(response) => AcpEvent::Done {
            stop_reason: StopReason::parse(
                serde_json::to_value(response.stop_reason)
                    .ok()
                    .as_ref()
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            ),
            usage: response
                .usage
                .as_ref()
                .map(agy_usage::raw_usage)
                .map(TurnUsage::Agy),
        },
        Err(error) => AcpEvent::Failed(format!("ACP prompt failed: {}", error.message)),
    }
}

async fn converse(
    connection: &ConnectionTo<Agent>,
    opening: &LiveOpening,
    ready: mpsc::Sender<Result<String, String>>,
    mut commands: queue::UnboundedReceiver<Command>,
    events: &mpsc::Sender<AcpEvent>,
) -> Result<(), agent_client_protocol::Error> {
    let (session, model) = match opening.open(connection).await {
        Ok(opened) => opened,
        Err(message) => {
            ready.send(Err(message)).ok();
            return Ok(());
        }
    };
    ready.send(Ok(model)).ok();
    while let Some(command) = commands.next().await {
        match command {
            Command::Prompt(text) => {
                match prompt(connection, &session, opening, text, &mut commands).await {
                    Some(event) => events.send(event).ok(),
                    None => break,
                };
            }
            Command::Cancel => {
                connection
                    .send_notification(CancelNotification::new(session.clone()))
                    .ok();
            }
            Command::Close => break,
        }
    }
    connection
        .send_request(CloseSessionRequest::new(session))
        .block_task()
        .await
        .ok();
    Ok(())
}

impl AcpLive {
    pub fn open(launch: LiveLaunch<'_>) -> Result<Self, String> {
        Self::open_cancellable(launch, None)
    }

    pub fn open_cancellable(
        launch: LiveLaunch<'_>,
        cancel: Option<&ralph_core::cancel::CancelToken>,
    ) -> Result<Self, String> {
        if cancel.is_some_and(ralph_core::cancel::CancelToken::is_cancelled) {
            return Err("Tour cancelled".into());
        }
        let (command, opening, policy) = launch.prepare();
        let (mut child, stdin, stdout, stderr) = spawn_in_shell(command)
            .map_err(|error| format!("could not start ACP process: {error}"))?;
        let log = CappedLog::new(None, "live");
        drain_stderr(stderr, Arc::clone(&log));
        let (events, receiver) = mpsc::channel();
        let (commands, command_rx) = queue::unbounded();
        let (ready, ready_rx) = mpsc::channel();
        thread::spawn(move || {
            let observer = opening.observer();
            let update_events = events.clone();
            let request_events = events.clone();
            let converse_events = events.clone();
            let outcome = block_on(
                Client
                    .builder()
                    .on_receive_request(
                        async move |request: RawPermissionRequest, responder, cx| {
                            answer(&policy, &request, responder, &request_events, &cx);
                            Ok(())
                        },
                        agent_client_protocol::on_receive_request!(),
                    )
                    .on_receive_notification(
                        async move |notification: RawUpdate, _cx| {
                            if let Some(event) = observer.route(notification) {
                                update_events.send(event).ok();
                            }
                            Ok(())
                        },
                        agent_client_protocol::on_receive_notification!(),
                    )
                    .connect_with(
                        transport::streams(stdin, stdout, log),
                        |connection: ConnectionTo<Agent>| async move {
                            converse(&connection, &opening, ready, command_rx, &converse_events)
                                .await
                        },
                    ),
            );
            if let Err(error) = outcome {
                events
                    .send(AcpEvent::Failed(format!("ACP connection failed: {error}")))
                    .ok();
            }
        });
        let deadline = Instant::now() + READY_TIMEOUT;
        let ready = loop {
            if cancel.is_some_and(ralph_core::cancel::CancelToken::is_cancelled) {
                stop_child(&mut child);
                return Err("Tour cancelled".into());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            let wait = if cancel.is_some() {
                remaining.min(Duration::from_millis(100))
            } else {
                remaining
            };
            match ready_rx.recv_timeout(wait) {
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => continue,
                result => break result,
            }
        };
        match ready {
            Ok(Ok(model)) => Ok(Self {
                child: Some(child),
                #[cfg(test)]
                alive: None,
                commands,
                events: receiver,
                model,
            }),
            Ok(Err(message)) => {
                stop_child(&mut child);
                Err(message)
            }
            Err(_) => {
                stop_child(&mut child);
                Err(format!(
                    "ACP process did not become ready within {}s",
                    READY_TIMEOUT.as_secs()
                ))
            }
        }
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn prompt(&self, text: &str) -> Result<(), String> {
        self.commands
            .unbounded_send(Command::Prompt(text.to_string()))
            .map_err(|_| "ACP session is closed".to_string())
    }

    pub fn next(&self, wait: Duration) -> Option<AcpEvent> {
        self.events.recv_timeout(wait).ok()
    }

    pub fn cancel(&self) {
        self.commands.unbounded_send(Command::Cancel).ok();
    }

    pub fn is_alive(&mut self) -> bool {
        match &mut self.child {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            #[cfg(test)]
            None => self
                .alive
                .as_ref()
                .is_some_and(|alive| alive.load(Ordering::SeqCst)),
            #[cfg(not(test))]
            None => false,
        }
    }

    pub fn close(self) {
        self.commands.unbounded_send(Command::Close).ok();
        while self.events.recv_timeout(SHUTDOWN_GRACE).is_ok() {}
    }

    #[cfg(all(test, unix))]
    pub(crate) fn open_agy_unix(
        stream: std::os::unix::net::UnixStream,
        alive: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        use agent_client_protocol::ByteStreams;

        let read_stream = stream.try_clone().map_err(|e| e.to_string())?;
        let (_, opening, policy) = LiveLaunch::Agy(AcpOpen {
            cwd: Path::new("/tmp"),
            add_dirs: Vec::new(),
            servers: Vec::new(),
            model: None,
            effort: None,
            launch: AgyLaunchMode::Interactive(AgyMode::Default),
            policy: PermissionPolicy::RejectAll,
        })
        .prepare();
        let (events, receiver) = mpsc::channel();
        let (commands, command_rx) = queue::unbounded();
        let (ready, ready_rx) = mpsc::channel();
        thread::spawn(move || {
            let observer = opening.observer();
            let update_events = events.clone();
            let request_events = events.clone();
            let converse_events = events.clone();
            let streams = ByteStreams::new(
                blocking::Unblock::new(stream),
                blocking::Unblock::new(read_stream),
            );
            let outcome = block_on(
                Client
                    .builder()
                    .on_receive_request(
                        async move |request: RawPermissionRequest, responder, cx| {
                            answer(&policy, &request, responder, &request_events, &cx);
                            Ok(())
                        },
                        agent_client_protocol::on_receive_request!(),
                    )
                    .on_receive_notification(
                        async move |notification: RawUpdate, _cx| {
                            if let Some(event) = observer.route(notification) {
                                update_events.send(event).ok();
                            }
                            Ok(())
                        },
                        agent_client_protocol::on_receive_notification!(),
                    )
                    .connect_with(streams, |connection: ConnectionTo<Agent>| async move {
                        converse(&connection, &opening, ready, command_rx, &converse_events).await
                    }),
            );
            if let Err(error) = outcome {
                events
                    .send(AcpEvent::Failed(format!("ACP connection failed: {error}")))
                    .ok();
            }
        });
        let model = ready_rx
            .recv_timeout(READY_TIMEOUT)
            .map_err(|_| "ACP test stub did not become ready".to_string())??;
        Ok(Self {
            child: None,
            alive: Some(alive),
            commands,
            events: receiver,
            model,
        })
    }
}

impl Drop for AcpLive {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            stop_child(child);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_tools::chat_tool_policy;
    use serde_json::{json, Value};

    fn request(name: &str, kinds: &[&str]) -> Value {
        let options: Vec<Value> = kinds
            .iter()
            .enumerate()
            .map(|(index, kind)| json!({"optionId": format!("o{index}"), "name": *kind, "kind": *kind}))
            .collect();
        json!({"sessionId": "s", "toolCall": {"toolCallId": "c", "name": name, "title": "do it", "rawInput": {"command": "ls"}}, "options": options})
    }

    fn chat() -> PermissionPolicy {
        PermissionPolicy::Chat(chat_tool_policy(["ralph-chat"]))
    }

    #[test]
    fn fx_raw_update_tolerates_bad_ids() {
        let update = json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "hello"}});
        for id in [json!("session"), json!("")] {
            let input = json!({"sessionId": id, "update": update});
            let raw: RawUpdate = serde_json::from_value(input.clone()).unwrap();
            assert_eq!(serde_json::to_value(raw).unwrap(), input);
        }
        for id in [json!(null), json!(42), json!(true), json!([]), json!({})] {
            let raw: RawUpdate =
                serde_json::from_value(json!({"sessionId": id, "update": update})).unwrap();
            assert_eq!(
                serde_json::to_value(raw).unwrap(),
                json!({"sessionId": "", "update": update})
            );
        }
        let raw: RawUpdate = serde_json::from_value(json!({"update": update})).unwrap();
        assert_eq!(
            serde_json::to_value(raw).unwrap(),
            json!({"sessionId": "", "update": update})
        );
        let raw: RawUpdate = serde_json::from_value(json!({"sessionId": "session"})).unwrap();
        assert_eq!(
            serde_json::to_value(raw).unwrap(),
            json!({"sessionId": "session", "update": null})
        );
    }

    #[test]
    fn fx_notices_never_enter_the_queue() {
        assert!(matches!(
            FxUpdateEnvelope::deserialize(&json!({"sessionUpdate": "future_update"})),
            Ok(FxUpdateEnvelope {
                session_update: FxUpdateKind::Other
            })
        ));
        for update in [
            json!({"sessionUpdate": "notice", "severity": "info", "title": "info"}),
            json!({"sessionUpdate": "notice", "severity": "warning", "title": "warning"}),
            json!({"sessionUpdate": "notice", "severity": "future", "title": "future"}),
            json!({"sessionUpdate": "notice", "severity": "info"}),
            json!({"sessionUpdate": "notice", "severity": "info", "title": "extra", "content": {"type": "text", "text": "hidden"}}),
        ] {
            let notification: RawUpdate =
                serde_json::from_value(json!({"sessionId": "s", "update": update})).unwrap();
            assert!(LiveObserver::Fx.route(notification).is_none());
        }
        for update in [
            json!({"sessionUpdate": "future_update", "value": 1}),
            json!({"value": 1}),
            json!({"sessionUpdate": null}),
            json!({"sessionUpdate": 42}),
            json!({"sessionUpdate": 0}),
            json!({"sessionUpdate": {"notice": null}}),
            json!(null),
            json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "[context] genuine reply"}}),
            json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "thought"}}),
            json!({"sessionUpdate": "tool_call", "toolCallId": "tool", "title": "tool"}),
            json!({"sessionUpdate": "usage_update", "used": 1, "size": 2}),
        ] {
            let notification: RawUpdate =
                serde_json::from_value(json!({"sessionId": "s", "update": update})).unwrap();
            match LiveObserver::Fx.route(notification) {
                Some(AcpEvent::Update(forwarded)) => assert_eq!(forwarded, update),
                _ => panic!("expected unchanged update"),
            }
        }
    }

    #[test]
    fn fx_system_bytes_after_cleanup() {
        for bytes in [65_535, 65_536, 65_537] {
            for text in ["a".repeat(bytes), format!("{}😀", "a".repeat(bytes - 4))] {
                assert_eq!(
                    SystemPrompt::try_from(text).is_ok(),
                    bytes <= 65_536,
                    "{bytes}"
                );
            }
        }
        assert!(SystemPrompt::try_from(format!("{}\u{1}", "a".repeat(65_536))).is_ok());
        assert!(matches!(
            SystemPrompt::try_from(format!("{}\u{1}a", "a".repeat(65_536))),
            Err(system_prompt::SystemPromptError::TooLarge { bytes: 65_537 })
        ));
        assert!(matches!(
            SystemPrompt::try_from(" \n\u{1}\t".to_string()),
            Err(system_prompt::SystemPromptError::Blank)
        ));
        let quotes = "\"".repeat(65_536);
        let system = SystemPrompt::try_from(quotes.clone()).unwrap();
        assert_eq!(serde_json::to_value(system).unwrap(), json!(quotes));
        assert!(
            SystemPrompt::try_from(ralph_core::claude_md::append_claude_md(
                &"a".repeat(65_533),
                "b"
            ))
            .is_ok()
        );
        assert!(
            SystemPrompt::try_from(ralph_core::claude_md::append_claude_md(
                &"a".repeat(65_534),
                "b"
            ))
            .is_err()
        );
    }

    #[test]
    fn fx_native_capability_and_system_prompt() {
        assert!(SystemPrompt::try_from("\u{0001} ".to_string()).is_err());
        let system = SystemPrompt::try_from("rules\u{0001}".to_string()).unwrap();
        assert!(fx::check_capability(&json!({"protocolVersion": 1, "agentCapabilities": {"sessionCapabilities": {"systemPrompt": {}}}})).is_ok());
        assert!(
            fx::check_capability(&json!({"protocolVersion": 1, "agentCapabilities": {}})).is_err()
        );
        assert!(fx::check_capability(&json!({"protocolVersion": 2, "agentCapabilities": {"sessionCapabilities": {"systemPrompt": {}}}})).is_err());
        let mcp = FxChatMcp::from_claude_config(b"{}").unwrap();
        let request = fx::new_request(Path::new("/tmp"), &system, &mcp);
        assert_eq!(
            request["systemPrompt"],
            json!([{"type":"text", "text":"rules"}])
        );
        assert_eq!(request["mcpServers"], json!([]));
        assert_eq!(request["_meta"]["fx"]["profileMcpServers"], json!(true));
    }

    #[test]
    fn fx_launch_and_completion_preserve_custom_model_and_reject_bad_usage() {
        let selection: crate::config::FxChat =
            serde_json::from_value(json!({"provider":"custom", "model":"alias", "effort":"high"}))
                .unwrap();
        let launch = LiveLaunch::Fx {
            cwd: Path::new("/tmp"),
            selection: &selection,
            system: SystemPrompt::try_from("rules".to_string()).unwrap(),
            mcp: FxChatMcp::from_claude_config(b"{}").unwrap(),
        };
        let (command, _, _) = launch.prepare();
        assert_eq!(command.get_program(), "fx");
        assert_eq!(
            command
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            [
                "acp",
                "--provider",
                "custom",
                "--model",
                "alias",
                "--effort",
                "high",
                "--ask"
            ]
        );
        assert_eq!(
            fx::model(
                &json!({"configOptions":[{"id":"model","currentValue":"actual"}]}),
                "alias"
            ),
            "actual"
        );
        assert!(matches!(
            fx::finished(
                json!({"stopReason":"end_turn", "usage":{"inputTokens":2, "outputTokens":3, "cacheReadTokens":4}})
            ),
            AcpEvent::Done {
                stop_reason: StopReason::EndTurn,
                usage: Some(TurnUsage::Fx(Err(_)))
            }
        ));
    }

    #[test]
    fn fx_usage_keeps_reply_completion_when_counts_are_missing_or_invalid() {
        for usage in [
            json!(null),
            json!({"inputTokens": "bad", "outputTokens": 3}),
            json!({"inputTokens": 3, "outputTokens": 1, "reasoningTokens": 2}),
        ] {
            assert!(matches!(
                fx::finished(json!({"stopReason":"end_turn", "usage":usage})),
                AcpEvent::Done {
                    stop_reason: StopReason::EndTurn,
                    usage: Some(TurnUsage::Fx(Err(_)))
                }
            ));
        }
        assert!(matches!(
            fx::finished(
                json!({"stopReason":"end_turn", "usage":{"inputTokens":7, "outputTokens":3, "cacheReadTokens":4}})
            ),
            AcpEvent::Done {
                usage: Some(TurnUsage::Fx(Ok(_))),
                ..
            }
        ));
    }

    #[test]
    fn agy_launch_owns_opening_and_preserves_settings() {
        let cwd = PathBuf::from("/tmp");
        let model = String::from("model");
        let launch = LiveLaunch::Agy(AcpOpen {
            cwd: &cwd,
            add_dirs: vec![PathBuf::from("/tmp/addon")],
            servers: Vec::new(),
            model: Some(&model),
            effort: Some("high"),
            launch: AgyLaunchMode::Interactive(AgyMode::Default),
            policy: PermissionPolicy::RejectAll,
        });
        let (command, opening, policy) = launch.prepare();
        assert_eq!(command.get_current_dir(), Some(cwd.as_path()));
        assert!(command.get_args().any(|arg| arg == "/tmp/addon"));
        let LiveOpening::Agy(opening) = opening else {
            panic!("expected agy opening")
        };
        assert_eq!(opening.model.as_deref(), Some("model"));
        assert_eq!(opening.effort.as_deref(), Some("high"));
        assert_eq!(policy, PermissionPolicy::RejectAll);
    }

    #[test]
    fn agy_completion_routes_stop_and_usage() {
        let response: PromptResponse = serde_json::from_value(json!({
            "stopReason": "end_turn",
            "usage": {"inputTokens": 7, "outputTokens": 3, "totalTokens": 10}
        }))
        .unwrap();
        assert!(matches!(
            finished(Ok(response)),
            AcpEvent::Done {
                stop_reason: StopReason::EndTurn,
                usage: Some(TurnUsage::Agy(_)),
            }
        ));
    }

    #[test]
    fn ambiguous_mcp_names_require_an_unclassified_approval() {
        let policy = PermissionPolicy::Chat(chat_tool_policy([
            "foo",
            "foo_bar",
            "mcptools",
            "mcptools_call",
        ]));
        for name in ["mcp_foo_bar_baz", "mcp_mcptools_call_tool"] {
            let Some(Decision::Ask(ask)) =
                decide(&policy, &request(name, &["allow_once", "reject_once"]))
            else {
                panic!("expected approval for {name}");
            };
            assert_eq!(ask.content.tool, format!("ambiguous MCP tool {name}"));
        }
        assert!(matches!(
            decide(&policy, &request("mcp_foo_other", &["allow_once"])),
            Some(Decision::Select(_))
        ));
        assert!(matches!(
            decide(
                &policy,
                &request("mcp_mcptools_find_tools", &["allow_once"])
            ),
            Some(Decision::Select(_))
        ));
    }

    #[test]
    fn decide_reject_all_selects_reject_option() {
        let chosen = decide(
            &PermissionPolicy::RejectAll,
            &request("run_command", &["allow_once", "reject_once"]),
        );
        assert_eq!(chosen, Some(Decision::Select("o1".to_string())));
        let none = decide(&PermissionPolicy::RejectAll, &request("x", &["allow_once"]));
        assert_eq!(none, None);
    }

    #[test]
    fn decide_chat_allows_chat_mcp_tool() {
        let chosen = decide(
            &chat(),
            &request("mcp_ralph-chat_report", &["reject_once", "allow_once"]),
        );
        assert_eq!(chosen, Some(Decision::Select("o1".to_string())));
    }

    #[test]
    fn decide_chat_asks_for_run_command() {
        let Some(Decision::Ask(ask)) = decide(
            &chat(),
            &request("run_command", &["allow_once", "reject_once"]),
        ) else {
            panic!("expected Ask")
        };
        assert_eq!(ask.content.tool, "run_command");
        assert_eq!(ask.content.summary, "do it");
        assert_eq!(ask.input, json!({"command": "ls"}));
    }

    #[test]
    fn decide_chat_asks_when_no_allow_option() {
        let chosen = decide(&chat(), &request("mcp_ralph-chat_report", &["reject_once"]));
        assert!(matches!(chosen, Some(Decision::Ask(_))));
    }
}
