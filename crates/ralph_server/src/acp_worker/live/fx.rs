use super::*;
use agent_client_protocol::UntypedMessage;
use ralph_core::worker::{fx_usage, FxUsage};
use serde_json::json;

pub(super) struct FxOpening {
    pub cwd: PathBuf,
    pub model: String,
    pub system: SystemPrompt,
    pub mcp: FxChatMcp,
}

pub(super) fn check_capability(response: &Value) -> Result<(), String> {
    if response["protocolVersion"].as_u64() != Some(1) {
        return Err("fx returned an unsupported ACP protocol version".into());
    }
    if !response["agentCapabilities"]["sessionCapabilities"]["systemPrompt"].is_object() {
        return Err("fx does not support native system prompts".into());
    }
    Ok(())
}

pub(super) fn new_request(cwd: &Path, system: &SystemPrompt, mcp: &FxChatMcp) -> Value {
    json!({"cwd": cwd, "mcpServers": mcp.servers(), "systemPrompt": [{"type": "text", "text": system.0}], "_meta": {"fx": {"profileMcpServers": true}}})
}

pub(super) fn model<'a>(response: &'a Value, fallback: &'a str) -> &'a str {
    response["configOptions"]
        .as_array()
        .and_then(|options| options.iter().find(|option| option["id"] == "model"))
        .and_then(|option| option["currentValue"].as_str())
        .filter(|value| !value.is_empty())
        .unwrap_or(fallback)
}

async fn request(
    connection: &ConnectionTo<Agent>,
    method: &str,
    value: Value,
) -> Result<Value, String> {
    let request = UntypedMessage::new(method, value).map_err(|error| error.to_string())?;
    connection
        .send_request(request)
        .block_task()
        .await
        .map_err(|error| format!("fx {method} failed: {}", error.message))
}

pub(super) async fn open(
    connection: &ConnectionTo<Agent>,
    opening: &FxOpening,
) -> Result<(SessionId, String), String> {
    let init = request(
        connection,
        "initialize",
        json!({"protocolVersion": 1, "clientCapabilities": {}}),
    )
    .await?;
    check_capability(&init)?;
    let response = request(
        connection,
        "session/new",
        new_request(&opening.cwd, &opening.system, &opening.mcp),
    )
    .await?;
    let id = response["sessionId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("fx session response has no id")?;
    Ok((
        SessionId::new(id.to_string()),
        model(&response, &opening.model).to_string(),
    ))
}

pub(super) async fn prompt(
    connection: &ConnectionTo<Agent>,
    session: &SessionId,
    text: String,
) -> AcpEvent {
    match request(
        connection,
        "session/prompt",
        json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]}),
    )
    .await
    {
        Ok(response) => finished(response),
        Err(message) => AcpEvent::Failed(message),
    }
}

pub(super) fn finished(response: Value) -> AcpEvent {
    let usage = serde_json::from_value::<FxUsage>(response["usage"].clone())
        .map_err(|error| format!("invalid fx usage: {error}"))
        .and_then(|usage| fx_usage(usage).map_err(str::to_string));
    AcpEvent::Done {
        stop_reason: StopReason::parse(response["stopReason"].as_str().unwrap_or_default()),
        usage: Some(TurnUsage::Fx(usage)),
    }
}
