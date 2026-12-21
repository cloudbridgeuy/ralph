use super::*;
use agent_client_protocol::schema::v1::{ClientSessionCapabilities, NoticeCapabilities};
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::{RawJsonRpcMessage, UntypedMessage};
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
    json!({"cwd": cwd, "mcpServers": mcp.servers(), "systemPrompt": [{"type": "text", "text": system}], "_meta": {"fx": {"profileMcpServers": true}}})
}

pub(super) fn model<'a>(response: &'a Value, fallback: &'a str) -> &'a str {
    response["configOptions"]
        .as_array()
        .and_then(|options| options.iter().find(|option| option["id"] == "model"))
        .and_then(|option| option["currentValue"].as_str())
        .filter(|value| !value.is_empty())
        .unwrap_or(fallback)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct FxInitializeRequest {
    protocol_version: ProtocolVersion,
    client_capabilities: FxClientCapabilities,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct FxClientCapabilities {
    session: ClientSessionCapabilities,
}

impl FxInitializeRequest {
    fn new() -> Self {
        Self {
            protocol_version: ProtocolVersion::V1,
            client_capabilities: FxClientCapabilities {
                session: ClientSessionCapabilities::new().notices(NoticeCapabilities::new()),
            },
        }
    }
}

#[derive(Clone, Copy)]
enum FxMethod {
    Initialize,
    SessionNew,
    SessionPrompt,
}

impl FxMethod {
    fn wire_name(self) -> &'static str {
        match self {
            Self::Initialize => "initialize",
            Self::SessionNew => "session/new",
            Self::SessionPrompt => "session/prompt",
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("fx request frame is too large: {bytes} bytes (maximum 8388608)")]
struct FxFrameTooLarge {
    bytes: usize,
}

async fn request(
    connection: &ConnectionTo<Agent>,
    method: FxMethod,
    params: impl serde::Serialize,
) -> Result<Value, String> {
    let method = method.wire_name();
    let request = UntypedMessage::new(method, params).map_err(|error| error.to_string())?;
    let pending = connection.prepare_request(request.clone());
    let (name, params) = request.into_parts();
    let frame = RawJsonRpcMessage::request(name, params, pending.id().clone())
        .map_err(|error| error.to_string())?;
    let bytes = serde_json::to_vec(&frame)
        .map_err(|error| error.to_string())?
        .len();
    if bytes > 8 * 1024 * 1024 {
        return Err(format!("fx {method} failed: {}", FxFrameTooLarge { bytes }));
    }
    pending
        .block_task()
        .await
        .map_err(|error| format!("fx {method} failed: {}", error.message))
}

pub(super) async fn open(
    connection: &ConnectionTo<Agent>,
    opening: &FxOpening,
) -> Result<(SessionId, String), String> {
    let init = request(connection, FxMethod::Initialize, FxInitializeRequest::new()).await?;
    check_capability(&init)?;
    let response = request(
        connection,
        FxMethod::SessionNew,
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
        FxMethod::SessionPrompt,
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::acp_worker::stub_socket;
    use agent_client_protocol::{ByteStreams, Client};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    #[test]
    fn fx_methods_match_the_wire() {
        assert_eq!(FxMethod::Initialize.wire_name(), "initialize");
        assert_eq!(FxMethod::SessionNew.wire_name(), "session/new");
        assert_eq!(FxMethod::SessionPrompt.wire_name(), "session/prompt");
    }

    #[test]
    fn fx_initialize_advertises_only_notices() {
        assert_eq!(
            serde_json::to_value(FxInitializeRequest::new()).unwrap(),
            json!({"protocolVersion": 1, "clientCapabilities": {"session": {"notices": {}}}})
        );
    }

    #[test]
    fn fx_frame_counts_json_and_id() {
        const LIMIT: usize = 8 * 1024 * 1024;
        let (client_sock, server_sock) = UnixStream::pair().unwrap();
        let client_read = client_sock.try_clone().unwrap();
        let client_shutdown = client_sock.try_clone().unwrap();
        server_sock
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        server_sock
            .set_write_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        let mut server_write = server_sock.try_clone().unwrap();
        let server = std::thread::spawn(move || {
            let mut reader = BufReader::new(server_sock);
            let mut frames = Vec::new();
            loop {
                let mut line = Vec::new();
                match reader.read_until(b'\n', &mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        let value: Value = serde_json::from_slice(&line).unwrap();
                        let id = value["id"].clone();
                        frames.push(line);
                        writeln!(
                            server_write,
                            "{}",
                            json!({"jsonrpc": "2.0", "id": id, "result": {}})
                        )
                        .unwrap();
                    }
                    Err(error) => panic!("peer read failed: {error}"),
                }
            }
            frames
        });
        let streams = ByteStreams::new(
            blocking::Unblock::new(client_sock),
            blocking::Unblock::new(client_read),
        );
        let (results_tx, results_rx) = std::sync::mpsc::channel();
        let result = futures::executor::block_on(Client.builder().connect_with(
            streams,
            move |conn: ConnectionTo<Agent>| async move {
                let method = FxMethod::SessionPrompt;
                let sample =
                    UntypedMessage::new(method.wire_name(), json!({"text": "\"\\\n"})).unwrap();
                let pending = conn.prepare_request(sample.clone());
                let (name, params) = sample.into_parts();
                let frame = RawJsonRpcMessage::request(name, params, pending.id().clone()).unwrap();
                let base = serde_json::to_vec(&frame).unwrap().len();
                drop(pending);
                let mut results = Vec::new();
                for size in [LIMIT - 1, LIMIT, LIMIT + 1] {
                    let value = json!({"text": format!("\"\\\n{}", "x".repeat(size - base))});
                    results.push(request(&conn, method, value).await);
                }
                results_tx.send(results).unwrap();
                Ok(())
            },
        ));
        stub_socket::hang_up(client_shutdown);
        let frames = server.join().unwrap();
        assert!(result.is_ok());
        assert_eq!(frames.len(), 2, "oversized frame reached peer");
        let mut results = results_rx.recv().unwrap().into_iter();
        assert!(results.next().unwrap().is_ok());
        assert!(results.next().unwrap().is_ok());
        let error = results
            .next()
            .unwrap()
            .expect_err("oversized request was sent");
        assert!(
            error.contains(&(LIMIT + 1).to_string()),
            "error omitted frame byte count"
        );
        assert!(error.contains("session/prompt"), "error omitted method");
        assert!(!error.contains("xxx"), "error exposed request content");
        for (frame, size) in frames.iter().zip([LIMIT - 1, LIMIT]) {
            assert_eq!(frame.len() - 1, size);
            let value: Value = serde_json::from_slice(frame).unwrap();
            assert_eq!(value["method"], "session/prompt");
            assert!(value["id"].is_string());
            assert!(value["params"]["text"]
                .as_str()
                .unwrap()
                .starts_with("\"\\\n"));
        }
    }
}
