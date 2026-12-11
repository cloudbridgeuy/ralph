use super::Opening;
use crate::watches::locked;
use agent_client_protocol::schema::v1::{
    CloseSessionRequest, LoadSessionRequest, NewSessionRequest, SessionId, SessionModeState,
    SetSessionConfigOptionRequest, SetSessionModeRequest,
};
use agent_client_protocol::{Agent, ConnectionTo, UntypedMessage};
use futures::{channel::oneshot, FutureExt};
use ralph_core::worker::{
    agy_effort_available, agy_effort_confirmed, agy_model_base, agy_selection, AgyMode,
    PermissionMode, AUTH_REQUIRED_CODE,
};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Selection {
    pub(super) model: String,
    pub(super) effort: Option<String>,
}

type Pending = Option<(String, String, oneshot::Sender<serde_json::Value>)>;
pub(super) type Updates = Arc<Mutex<Pending>>;

pub(super) fn observe(updates: &Updates, session: &str, update: &serde_json::Value) {
    let mut pending = locked(updates);
    let Some((wanted, model, _)) = pending.as_ref() else {
        return;
    };
    let matches = wanted == session
        && update["sessionUpdate"] == "config_option_update"
        && update["configOptions"].as_array().is_some_and(|options| {
            options
                .iter()
                .any(|option| option["id"] == "model" && option["currentValue"] == *model)
        });
    if matches {
        if let Some((_, _, sender)) = pending.take() {
            sender.send(update.clone()).ok();
        }
    }
}

pub(super) fn command(program: &str, mode: PermissionMode) -> Command {
    let mut command = Command::new(program);
    command.arg("acp");
    if program == "agy" && mode == PermissionMode::Yolo {
        command.arg("--dangerously-skip-permissions");
    }
    command
}

pub(super) fn command_with_dirs(program: &str, mode: PermissionMode, dirs: &[PathBuf]) -> Command {
    let mut command = command(program, mode);
    if program == "agy" {
        for dir in dirs {
            command.arg("--add-dir").arg(dir);
        }
    }
    command
}

pub(super) fn worker_session_mode(mode: PermissionMode) -> Option<AgyMode> {
    match mode {
        PermissionMode::Ask => Some(AgyMode::Default),
        PermissionMode::Yolo => None,
    }
}

pub(super) fn mode_to_set(
    target: Option<AgyMode>,
    state: Option<&SessionModeState>,
) -> Result<Option<AgyMode>, String> {
    let Some(wanted) = target else {
        return Ok(None);
    };
    let state = state.ok_or_else(|| "agy did not report its session mode".to_string())?;
    if state.current_mode_id.0.as_ref() == wanted.as_str() {
        return Ok(None);
    }
    if !state
        .available_modes
        .iter()
        .any(|item| item.id.0.as_ref() == wanted.as_str())
    {
        return Err(format!(
            "agy did not advertise session mode '{}'",
            wanted.as_str()
        ));
    }
    Ok(Some(wanted))
}

pub(super) async fn apply_mode(
    connection: &ConnectionTo<Agent>,
    session: &SessionId,
    target: Option<AgyMode>,
    state: Option<&SessionModeState>,
) -> Result<(), String> {
    if let Some(wanted) = mode_to_set(target, state)? {
        connection
            .send_request(SetSessionModeRequest::new(session.clone(), wanted.as_str()))
            .block_task()
            .await
            .map_err(|error| {
                format!(
                    "agy could not set session mode '{}': {}",
                    wanted.as_str(),
                    error.message
                )
            })?;
    }
    Ok(())
}

pub(super) fn session_failure(code: i32, message: &str) -> String {
    if code == AUTH_REQUIRED_CODE {
        "agy is not authenticated; sign in with `agy` and retry".into()
    } else {
        format!("agy session request failed: {message}")
    }
}

pub(super) async fn open(
    connection: &ConnectionTo<Agent>,
    opening: &Opening,
) -> Result<(SessionId, Selection), String> {
    let request = NewSessionRequest::new(opening.cwd.clone()).mcp_servers(opening.servers.clone());
    let response = connection
        .send_request(UntypedMessage::new("session/new", request).map_err(|e| e.to_string())?)
        .block_task()
        .await
        .map_err(|error| session_failure(i32::from(error.code), &error.message))?;
    let id = SessionId::new(
        response["sessionId"]
            .as_str()
            .ok_or("agy session response has no id")?
            .to_string(),
    );
    let result = apply(connection, &id, opening, &response).await;
    if result.is_err() {
        connection
            .send_request(CloseSessionRequest::new(id.clone()))
            .block_task()
            .await
            .ok();
    }
    result.map(|selection| (id, selection))
}

pub(super) async fn load(
    connection: &ConnectionTo<Agent>,
    opening: &Opening,
    id: SessionId,
) -> Result<(SessionId, Selection), String> {
    let request = LoadSessionRequest::new(id.clone(), opening.cwd.clone())
        .mcp_servers(opening.servers.clone());
    let response = connection
        .send_request(UntypedMessage::new("session/load", request).map_err(|e| e.to_string())?)
        .block_task()
        .await
        .map_err(|error| session_failure(i32::from(error.code), &error.message))?;
    let result = apply(connection, &id, opening, &response).await;
    if result.is_err() {
        connection
            .send_request(CloseSessionRequest::new(id.clone()))
            .block_task()
            .await
            .ok();
    }
    result.map(|selection| (id, selection))
}

async fn apply(
    connection: &ConnectionTo<Agent>,
    id: &SessionId,
    opening: &Opening,
    initial: &serde_json::Value,
) -> Result<Selection, String> {
    let model = agy_selection(opening.model.as_deref(), opening.effort.as_deref(), initial)?;
    let mut state = initial.clone();
    if let Some(ref model) = model {
        let primary = agy_model_base(model, initial);
        let same = initial["models"]["currentModelId"] == *model;
        let (send, receive) = oneshot::channel();
        *locked(&opening.updates) = Some((id.to_string(), primary.to_string(), send));
        let request = UntypedMessage::new(
            "session/set_model",
            serde_json::json!({"sessionId": id, "modelId": model}),
        )
        .map_err(|e| e.to_string())?;
        let set = connection
            .send_request(request)
            .block_task()
            .await
            .map_err(|e| format!("agy could not set model: {}", e.message));
        if set.is_err() {
            locked(&opening.updates).take();
        }
        set?;
        if !same {
            let timeout = blocking::unblock(|| std::thread::sleep(Duration::from_secs(8))).fuse();
            futures::pin_mut!(timeout);
            state = futures::select! { update = receive.fuse() => update.map_err(|_| "agy model update was lost".to_string())?, () = timeout => return Err("agy did not send updated model settings".to_string()), };
        }
        locked(&opening.updates).take();
        if let Some(suffix) = model
            .strip_prefix(primary)
            .and_then(|tail| tail.strip_prefix('-'))
        {
            if ["low", "medium", "high", "xhigh"].contains(&suffix)
                && !state["configOptions"].as_array().is_some_and(|items| {
                    items
                        .iter()
                        .any(|item| item["id"] == "thought_level" && item["currentValue"] == suffix)
                })
            {
                return Err(format!("agy did not confirm model '{model}'"));
            }
        }
    }
    agy_effort_available(opening.effort.as_deref(), &state)?;
    if let Some(effort) = opening.effort.as_deref() {
        let model = state["configOptions"]
            .as_array()
            .and_then(|items| items.iter().find(|item| item["id"] == "model"))
            .and_then(|item| item["currentValue"].as_str())
            .ok_or("agy did not report its current model")?;
        let result = connection
            .send_request(SetSessionConfigOptionRequest::new(
                id.clone(),
                "thought_level",
                effort,
            ))
            .block_task()
            .await
            .map_err(|error| format!("agy could not set effort: {}", error.message))?;
        let options = serde_json::to_value(result).map_err(|error| error.to_string())?;
        if !agy_effort_confirmed(&options, model, effort) {
            return Err("agy did not confirm the requested model and effort".to_string());
        }
        state = options;
    }
    let mode = initial
        .get("modes")
        .and_then(|value| serde_json::from_value(value.clone()).ok());
    apply_mode(connection, id, opening.session_mode, mode.as_ref()).await?;
    selection(initial, &state, model.as_deref())
}

pub(super) fn selection(
    initial: &serde_json::Value,
    state: &serde_json::Value,
    chosen: Option<&str>,
) -> Result<Selection, String> {
    let current = |id: &str| {
        state["configOptions"]
            .as_array()?
            .iter()
            .find(|item| item["id"] == id)?["currentValue"]
            .as_str()
            .map(str::to_string)
    };
    let effort = current("thought_level");
    let model = chosen
        .or_else(|| initial["models"]["currentModelId"].as_str())
        .ok_or("agy did not report its current model")?;
    let base = current("model");
    let candidate = base
        .as_ref()
        .zip(effort.as_ref())
        .map(|(base, effort)| format!("{base}-{effort}"));
    let model = candidate
        .filter(|candidate| {
            initial["models"]["availableModels"]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item["modelId"] == *candidate))
        })
        .unwrap_or_else(|| model.to_string());
    Ok(Selection { model, effort })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agy_yolo_uses_only_the_permission_flag() {
        let ask = command("agy", PermissionMode::Ask);
        let yolo = command("agy", PermissionMode::Yolo);
        let cursor = command("agent", PermissionMode::Yolo);
        assert_eq!(ask.get_args().collect::<Vec<_>>(), ["acp"]);
        assert_eq!(cursor.get_args().collect::<Vec<_>>(), ["acp"]);
        assert_eq!(
            yolo.get_args().collect::<Vec<_>>(),
            ["acp", "--dangerously-skip-permissions"]
        );
        let with_dirs = command_with_dirs(
            "agy",
            PermissionMode::Ask,
            &[PathBuf::from("/s/attachments"), PathBuf::from("/s/agy")],
        );
        assert_eq!(
            with_dirs.get_args().collect::<Vec<_>>(),
            ["acp", "--add-dir", "/s/attachments", "--add-dir", "/s/agy"]
        );
        let cursor_dirs =
            command_with_dirs("agent", PermissionMode::Ask, &[PathBuf::from("/s/agy")]);
        assert_eq!(cursor_dirs.get_args().collect::<Vec<_>>(), ["acp"]);
    }

    #[test]
    fn model_updates_are_matched_by_session_and_model() {
        let updates = Arc::new(Mutex::new(None));
        let (send, mut receive) = oneshot::channel();
        *locked(&updates) = Some(("s1".into(), "flash".into(), send));
        let update = serde_json::json!({"sessionUpdate":"config_option_update","configOptions":[{"id":"model","currentValue":"flash"}]});
        observe(&updates, "other", &update);
        observe(
            &updates,
            "s1",
            &serde_json::json!({"sessionUpdate":"config_option_update","configOptions":[{"id":"model","currentValue":"other"}]}),
        );
        assert!(matches!(receive.try_recv(), Ok(None)));
        observe(&updates, "s1", &update);
        assert!(matches!(receive.try_recv(), Ok(Some(value)) if value == update));
    }

    #[test]
    fn mode_to_set_targets_requested_mode_and_rejects_unadvertised() {
        use ralph_core::worker::AgyMode;
        assert_eq!(
            worker_session_mode(PermissionMode::Ask),
            Some(AgyMode::Default)
        );
        assert_eq!(worker_session_mode(PermissionMode::Yolo), None);
        let state = |current: &str, modes: &[&str]| -> SessionModeState {
            let available: Vec<_> = modes
                .iter()
                .map(|id| serde_json::json!({"id": id, "name": id}))
                .collect();
            serde_json::from_value(serde_json::json!({
                "currentModeId": current,
                "availableModes": available
            }))
            .unwrap()
        };
        let default_and_auto = state("default", &["default", "auto"]);
        let default_only = state("default", &["default"]);
        assert_eq!(mode_to_set(None, None), Ok(None));
        assert_eq!(mode_to_set(None, Some(&default_and_auto)), Ok(None));
        assert!(mode_to_set(Some(AgyMode::Auto), None).is_err());
        assert_eq!(
            mode_to_set(Some(AgyMode::Default), Some(&default_and_auto)),
            Ok(None)
        );
        assert_eq!(
            mode_to_set(Some(AgyMode::Auto), Some(&default_and_auto)),
            Ok(Some(AgyMode::Auto))
        );
        let err = mode_to_set(Some(AgyMode::Auto), Some(&default_only)).unwrap_err();
        assert!(err.contains("auto"), "{err}");
    }

    #[test]
    fn apply_mode_runs_after_model_setup_without_racing_observe() {
        use agent_client_protocol::{ByteStreams, Client, JsonRpcNotification};
        use ralph_core::worker::{AgyMode, AGY_AGENT};
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixStream;

        #[derive(Debug, Clone, serde::Serialize, serde::Deserialize, JsonRpcNotification)]
        #[serde(transparent)]
        #[notification(method = "session/update")]
        struct RawNote(serde_json::Value);

        let (client_sock, server_sock) = UnixStream::pair().unwrap();
        let client_read = client_sock.try_clone().unwrap();
        let mut server_write = server_sock.try_clone().unwrap();
        let calls = Arc::new(Mutex::new(Vec::<(String, Option<String>)>::new()));
        let recorded = Arc::clone(&calls);

        let server = std::thread::spawn(move || {
            let mut reader = BufReader::new(server_sock);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                let req: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
                let id = req["id"].clone();
                let method = req["method"].as_str().unwrap_or_default().to_string();
                let arg = req["params"]["modeId"]
                    .as_str()
                    .or_else(|| req["params"]["modelId"].as_str())
                    .map(str::to_string);
                locked(&recorded).push((method.clone(), arg));
                let send = |w: &mut UnixStream, msg: serde_json::Value| {
                    writeln!(w, "{msg}").unwrap();
                    w.flush().unwrap();
                };
                match method.as_str() {
                    "session/new" => send(
                        &mut server_write,
                        serde_json::json!({
                            "jsonrpc": "2.0", "id": id, "result": {
                                "sessionId": "s1",
                                "models": {
                                    "currentModelId": "gemini-4-neon-high",
                                    "availableModels": [
                                        {"modelId": "gemini-4-neon-high", "name": "High"},
                                        {"modelId": "gemini-4-neon-low", "name": "Low"}
                                    ]
                                },
                                "modes": {
                                    "currentModeId": "default",
                                    "availableModes": [
                                        {"id": "default", "name": "Default"},
                                        {"id": "auto", "name": "Auto"}
                                    ]
                                },
                                "configOptions": [
                                    {"id": "model", "name": "Model", "type": "select", "currentValue": "gemini-4-neon", "options": [{"value": "gemini-4-neon", "name": "Neon"}]},
                                    {"id": "thought_level", "name": "Thinking", "type": "select", "currentValue": "high", "options": [{"value": "low", "name": "Low"}, {"value": "high", "name": "High"}]}
                                ]
                            }
                        }),
                    ),
                    "session/set_model" => {
                        send(
                            &mut server_write,
                            serde_json::json!({"jsonrpc": "2.0", "id": id, "result": {}}),
                        );
                        send(
                            &mut server_write,
                            serde_json::json!({
                                "jsonrpc": "2.0", "method": "session/update",
                                "params": {
                                    "sessionId": "s1",
                                    "update": {
                                        "sessionUpdate": "config_option_update",
                                        "configOptions": [
                                            {"id": "model", "currentValue": "gemini-4-neon"},
                                            {"id": "thought_level", "currentValue": "low"}
                                        ]
                                    }
                                }
                            }),
                        );
                    }
                    "session/set_mode" => {
                        send(
                            &mut server_write,
                            serde_json::json!({"jsonrpc": "2.0", "id": id, "result": {}}),
                        );
                        // Delayed stale notification from set_mode would race if set_mode ran before set_model
                        send(
                            &mut server_write,
                            serde_json::json!({
                                "jsonrpc": "2.0", "method": "session/update",
                                "params": {
                                    "sessionId": "s1",
                                    "update": {
                                        "sessionUpdate": "config_option_update",
                                        "configOptions": [
                                            {"id": "model", "currentValue": "gemini-4-neon"},
                                            {"id": "thought_level", "currentValue": "high"}
                                        ]
                                    }
                                }
                            }),
                        );
                        break;
                    }
                    _ => send(
                        &mut server_write,
                        serde_json::json!({"jsonrpc": "2.0", "id": id, "result": {}}),
                    ),
                }
                line.clear();
            }
        });

        let updates = Arc::new(Mutex::new(None));
        let on_update = Arc::clone(&updates);
        let opening = Opening {
            agent: AGY_AGENT,
            launch: super::super::Launch::Fresh,
            cwd: PathBuf::from("/tmp"),
            servers: Vec::new(),
            worker_id: "live".into(),
            model: Some("gemini-4-neon-low".into()),
            permission_mode: PermissionMode::Ask,
            session_mode: Some(AgyMode::Auto),
            effort: None,
            updates,
            inbox: PathBuf::new(),
            scheduled: false,
        };
        let streams = ByteStreams::new(
            blocking::Unblock::new(client_sock),
            blocking::Unblock::new(client_read),
        );
        let result = futures::executor::block_on(
            Client
                .builder()
                .on_receive_notification(
                    async move |note: RawNote, _cx| {
                        let sid = note.0["sessionId"].as_str().unwrap_or_default();
                        observe(&on_update, sid, &note.0["update"]);
                        Ok(())
                    },
                    agent_client_protocol::on_receive_notification!(),
                )
                .connect_with(streams, |conn: ConnectionTo<Agent>| async move {
                    let (_, selected) = open(&conn, &opening).await.unwrap();
                    assert_eq!(selected.model, "gemini-4-neon-low");
                    Ok(())
                }),
        );
        assert!(result.is_ok(), "{result:?}");
        server.join().unwrap();
        let methods: Vec<_> = locked(&calls).clone();
        assert_eq!(
            methods,
            vec![
                ("session/new".into(), None),
                ("session/set_model".into(), Some("gemini-4-neon-low".into())),
                ("session/set_mode".into(), Some("auto".into())),
            ]
        );
    }

    #[test]
    fn agy_yolo_open_skips_session_set_mode_over_acp_stub() {
        use agent_client_protocol::{ByteStreams, Client};
        use ralph_core::worker::{AgyLaunchMode, AGY_AGENT};
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixStream;

        let launch = AgyLaunchMode::Yolo;
        let cmd = command_with_dirs(
            "agy",
            launch.process_permissions(),
            &[PathBuf::from("/s/agy")],
        );
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [
                "acp",
                "--dangerously-skip-permissions",
                "--add-dir",
                "/s/agy"
            ]
        );

        let (client_sock, server_sock) = UnixStream::pair().unwrap();
        let client_read = client_sock.try_clone().unwrap();
        let mut server_write = server_sock.try_clone().unwrap();
        let calls = Arc::new(Mutex::new(Vec::<String>::new()));
        let recorded = Arc::clone(&calls);

        let server = std::thread::spawn(move || {
            let mut reader = BufReader::new(server_sock);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                let req: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
                let id = req["id"].clone();
                let method = req["method"].as_str().unwrap_or_default().to_string();
                locked(&recorded).push(method.clone());
                let result = match method.as_str() {
                    "session/new" => serde_json::json!({
                        "sessionId": "s-yolo",
                        "models": {"currentModelId": "gemini-4-neon-high", "availableModels": [{"modelId": "gemini-4-neon-high", "name": "High"}]},
                        "modes": {"currentModeId": "default", "availableModes": [{"id": "default", "name": "Default"}, {"id": "auto", "name": "Auto"}]},
                        "configOptions": [
                            {"id": "model", "name": "Model", "type": "select", "currentValue": "gemini-4-neon", "options": [{"value": "gemini-4-neon", "name": "Neon"}]},
                            {"id": "thought_level", "name": "Thinking", "type": "select", "currentValue": "high", "options": [{"value": "high", "name": "High"}]}
                        ]
                    }),
                    _ => serde_json::json!({}),
                };
                writeln!(
                    server_write,
                    "{}",
                    serde_json::json!({"jsonrpc": "2.0", "id": id, "result": result})
                )
                .unwrap();
                server_write.flush().unwrap();
                if method == "session/close" {
                    break;
                }
                line.clear();
            }
        });

        let opening = Opening {
            agent: AGY_AGENT,
            launch: super::super::Launch::Fresh,
            cwd: PathBuf::from("/tmp"),
            servers: Vec::new(),
            worker_id: "live".into(),
            model: None,
            permission_mode: launch.process_permissions(),
            session_mode: launch.session_mode(),
            effort: None,
            updates: Arc::new(Mutex::new(None)),
            inbox: PathBuf::new(),
            scheduled: false,
        };
        let streams = ByteStreams::new(
            blocking::Unblock::new(client_sock),
            blocking::Unblock::new(client_read),
        );
        let result = futures::executor::block_on(Client.builder().connect_with(
            streams,
            |conn: ConnectionTo<Agent>| async move {
                let (sid, selected) = open(&conn, &opening).await.unwrap();
                assert_eq!(selected.model, "gemini-4-neon-high");
                conn.send_request(CloseSessionRequest::new(sid))
                    .block_task()
                    .await
                    .unwrap();
                Ok(())
            },
        ));
        assert!(result.is_ok(), "{result:?}");
        server.join().unwrap();
        assert_eq!(*locked(&calls), ["session/new", "session/close"]);
    }
}
