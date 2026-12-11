use crate::worker::{
    check_agent_version, Selection, SessionRecord, VerifiedAgents, VersionGate, SERVER_NAME,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const INITIALIZE: &str = "initialize";
pub const INITIALIZED: &str = "initialized";
pub const ACCOUNT_READ: &str = "account/read";
pub const MODEL_LIST: &str = "model/list";
pub const THREAD_START: &str = "thread/start";
pub const THREAD_RESUME: &str = "thread/resume";
pub const TURN_START: &str = "turn/start";
pub const THREAD_ARCHIVE: &str = "thread/archive";
pub const TURN_INTERRUPT: &str = "turn/interrupt";
pub const MCP_STARTUP_STATUS: &str = "mcpServer/startupStatus/updated";
pub const PROBED_VERSION: &str = "0.164.0";
pub const NOT_LOGGED_IN: &str = "codex is not logged in; run `codex login`";
const MIN_VERSION: (u64, u64) = (0, 162);

pub fn initialize_params(version: &str) -> Value {
    json!({
        "clientInfo": {"name": "ralph", "version": version},
        "capabilities": {"experimentalApi": true}
    })
}

pub const MODEL_LIST_MAX_PAGES: usize = 20;

pub fn model_list_params(cursor: Option<&str>) -> Value {
    let mut params = json!({"limit": 200, "includeHidden": true});
    if let Some(cursor) = cursor {
        params["cursor"] = json!(cursor);
    }
    params
}

pub fn next_cursor(page: &Value) -> Option<String> {
    page["nextCursor"].as_str().map(str::to_string)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxMode {
    ReadOnly,
    WorkspaceWrite,
    DangerFullAccess,
}

impl SandboxMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
            Self::DangerFullAccess => "danger-full-access",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::ReadOnly, Self::WorkspaceWrite, Self::DangerFullAccess]
            .into_iter()
            .find(|mode| mode.as_str() == text)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sandbox {
    pub mode: Option<SandboxMode>,
    pub writable_roots: Vec<PathBuf>,
    pub scratch: Option<PathBuf>,
}

pub fn thread_start_params(
    cwd: &Path,
    selection: &Selection,
    mcp_server: &Value,
    sandbox: &Sandbox,
) -> Value {
    let mut params = json!({
        "cwd": cwd,
        "approvalPolicy": "on-request",
        "approvalsReviewer": "user",
        "config": {
            "mcp_servers": {
                (SERVER_NAME): {
                    "command": mcp_server["command"],
                    "args": mcp_server["args"],
                    "required": true,
                    "default_tools_approval_mode": "approve"
                }
            },
            "projects": {
                (cwd.to_string_lossy().into_owned()): {"trust_level": "trusted"}
            }
        }
    });
    if let Some(mode) = sandbox.mode {
        params["sandbox"] = json!(mode.as_str());
        if mode == SandboxMode::WorkspaceWrite {
            workspace_write_config(&mut params["config"], sandbox);
        }
    }
    if let Some(model) = &selection.model {
        params["model"] = json!(model);
    }
    if let Some(effort) = &selection.effort {
        params["config"]["model_reasoning_effort"] = json!(effort);
    }
    params
}

fn workspace_write_config(config: &mut Value, sandbox: &Sandbox) {
    let mut write = json!({});
    if !sandbox.writable_roots.is_empty() {
        write["writable_roots"] = json!(sandbox.writable_roots);
    }
    if let Some(scratch) = &sandbox.scratch {
        write["exclude_slash_tmp"] = json!(true);
        write["exclude_tmpdir_env_var"] = json!(true);
        config["shell_environment_policy"] = json!({"set": {"TMPDIR": scratch}});
    }
    if write.as_object().is_some_and(|keys| !keys.is_empty()) {
        config["sandbox_workspace_write"] = write;
    }
}

pub fn verify_thread_start_params(cwd: &Path) -> Value {
    let mut params = thread_start_params(
        cwd,
        &Selection::default(),
        &Value::Null,
        &Sandbox::default(),
    );
    params["sandbox"] = json!("read-only");
    if let Some(config) = params["config"].as_object_mut() {
        config.remove("mcp_servers");
    }
    params
}

pub fn thread_archive_params(thread_id: &str) -> Value {
    json!({"threadId": thread_id})
}

pub fn record_selection(record: &SessionRecord) -> Selection {
    Selection {
        model: record.model.clone(),
        effort: record.effort.clone(),
    }
}

pub fn thread_resume_params(
    record: &SessionRecord,
    mcp_server: &Value,
    sandbox: &Sandbox,
) -> Value {
    let mut params =
        thread_start_params(&record.cwd, &record_selection(record), mcp_server, sandbox);
    params["threadId"] = json!(record.session_id);
    params["excludeTurns"] = json!(true);
    params
}

pub fn turn_start_params(thread_id: &str, text: &str, selection: &Selection) -> Value {
    let mut params = json!({"threadId": thread_id, "input": [{"type": "text", "text": text}]});
    if let Some(model) = &selection.model {
        params["model"] = json!(model);
    }
    if let Some(effort) = &selection.effort {
        params["effort"] = json!(effort);
    }
    params
}

pub fn turn_interrupt_params(thread_id: &str, turn_id: &str) -> Value {
    json!({"threadId": thread_id, "turnId": turn_id})
}

pub fn decode_turn_id(started: &Value) -> Option<String> {
    started["turn"]["id"].as_str().map(str::to_string)
}

pub fn decode_version(initialize: &Value) -> Option<String> {
    let agent = initialize.get("userAgent")?.as_str()?;
    let (_, version) = agent.split_whitespace().next()?.rsplit_once('/')?;
    Some(version.to_string())
}

const CODEX_GATE: VersionGate = VersionGate {
    agent: "codex",
    package: "codex-cli",
    min: MIN_VERSION,
    probed: PROBED_VERSION,
    protocol: "app-server",
    verifiable: true,
};

pub fn check_version(found: &str, verified: &VerifiedAgents) -> Result<Option<String>, String> {
    check_agent_version(&CODEX_GATE, found, verified)
}

pub fn version_detail(version: &str, warning: Option<&str>) -> String {
    match warning {
        Some(warning) => format!("{version} (probed {PROBED_VERSION}); {warning}"),
        None => format!("{version} (probed {PROBED_VERSION})"),
    }
}

pub fn check_login(account: &Value) -> Result<(), String> {
    let logged_out = account["account"].is_null() && account["requiresOpenaiAuth"] == json!(true);
    if logged_out {
        Err(NOT_LOGGED_IN.to_string())
    } else {
        Ok(())
    }
}

pub fn model_ids(list: &Value) -> Vec<String> {
    list["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| model["id"].as_str().or_else(|| model["model"].as_str()))
        .map(str::to_string)
        .collect()
}

pub fn check_model(requested: Option<&str>, available: &[String]) -> Result<(), String> {
    match requested {
        Some(model) if !available.iter().any(|id| id == model) => Err(format!(
            "codex does not list model '{model}'; available: {}",
            available.join(", ")
        )),
        _ => Ok(()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadInfo {
    pub id: String,
    pub model: Option<String>,
    pub effort: Option<String>,
}

pub fn decode_thread(started: &Value) -> Option<ThreadInfo> {
    let text = |value: &Value| value.as_str().map(str::to_string);
    Some(ThreadInfo {
        id: text(&started["thread"]["id"])?,
        model: text(&started["model"]),
        effort: text(&started["reasoningEffort"]),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum McpState {
    Starting,
    Ready,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpVerdict {
    Waiting,
    Ready,
    Failed { server: String, detail: String },
}

#[derive(Debug, Default)]
pub struct McpStartup {
    states: BTreeMap<String, McpState>,
}

impl McpStartup {
    pub fn observe(&mut self, method: &str, params: &Value) {
        let (true, Some(name), Some(status)) = (
            method == MCP_STARTUP_STATUS,
            params["name"].as_str(),
            params["status"].as_str(),
        ) else {
            return;
        };
        let state = match status {
            "ready" => McpState::Ready,
            "starting" => McpState::Starting,
            other => McpState::Failed(
                params["error"]
                    .as_str()
                    .map_or_else(|| other.to_string(), |error| format!("{other}: {error}")),
            ),
        };
        self.states.insert(name.to_string(), state);
    }

    pub fn verdict(&self, required: &[&str]) -> McpVerdict {
        let mut waiting = false;
        for server in required {
            match self.states.get(*server) {
                Some(McpState::Failed(detail)) => {
                    return McpVerdict::Failed {
                        server: (*server).to_string(),
                        detail: detail.clone(),
                    }
                }
                Some(McpState::Ready) => {}
                Some(McpState::Starting) | None => waiting = true,
            }
        }
        if waiting {
            McpVerdict::Waiting
        } else {
            McpVerdict::Ready
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::verified_entry;

    fn frame(line: &str) -> Value {
        serde_json::from_str(line).unwrap()
    }

    #[test]
    fn version_comes_from_the_initialize_user_agent() {
        let init = frame(
            r#"{"userAgent":"ralph-probe/0.162.1 (Mac OS 26.3.0; arm64) tmux-256color (ralph-probe; 0)","codexHome":"/h","platformFamily":"unix","platformOs":"macos"}"#,
        );
        assert_eq!(decode_version(&init).as_deref(), Some("0.162.1"));
        assert_eq!(decode_version(&json!({})), None);
    }

    #[test]
    fn versions_older_than_the_probe_are_refused_and_newer_ones_warn() {
        let none = VerifiedAgents::default();
        assert_eq!(check_version("0.162.1", &none), Ok(None));
        assert_eq!(check_version("0.162.0", &none), Ok(None));
        assert_eq!(check_version("0.162.9-alpha.1", &none), Ok(None));
        let old = check_version("0.161.4", &none).unwrap_err();
        assert!(old.contains("0.161.4") && old.contains(">= 0.162"));
        assert_eq!(check_version("0.164.0", &none), Ok(None));
        assert_eq!(check_version("0.163.0", &none), Ok(None));
        let warning = check_version("0.165.0", &none).unwrap().unwrap();
        assert!(warning.contains("0.165.0") && warning.contains("0.164.0"));
        assert!(warning.ends_with("run `ralph worker verify codex` to check this version."));
        assert!(check_version("1.0.0", &none).unwrap().is_some());
        assert!(check_version("garbage", &none).is_err());
    }

    #[test]
    fn the_verify_thread_has_no_mcp_server_and_a_read_only_sandbox() {
        let params = verify_thread_start_params(Path::new("/w"));
        assert_eq!(params["sandbox"], "read-only");
        assert_eq!(params["approvalPolicy"], "on-request");
        assert!(params["config"].get("mcp_servers").is_none());
        assert_eq!(params["config"]["projects"]["/w"]["trust_level"], "trusted");
        assert_eq!(thread_archive_params("t"), json!({"threadId": "t"}));
    }

    #[test]
    fn the_version_detail_names_a_newer_version_as_newer_than_probed() {
        let warning = check_version("0.165.0", &VerifiedAgents::default()).unwrap();
        let detail = version_detail("0.165.0", warning.as_deref());
        assert!(detail.contains("0.165.0"), "{detail}");
        assert!(detail.contains("newer than the probed 0.164.0"), "{detail}");
    }

    #[test]
    fn the_version_detail_of_a_probed_version_has_no_warning() {
        assert_eq!(version_detail("0.164.0", None), "0.164.0 (probed 0.164.0)");
    }

    #[test]
    fn a_verified_newer_version_is_silent() {
        let verified = VerifiedAgents::default().record(verified_entry(
            "codex",
            "0.165.0",
            false,
            "2026-11-02",
        ));
        assert_eq!(check_version("0.165.0", &verified), Ok(None));
        assert!(check_version("0.166.0", &verified).unwrap().is_some());
    }

    #[test]
    fn a_missing_account_that_needs_auth_is_not_logged_in() {
        let out = frame(r#"{"account":null,"requiresOpenaiAuth":true,"workspaceRouting":null}"#);
        assert_eq!(check_login(&out), Err(NOT_LOGGED_IN.to_string()));
        let chatgpt = frame(
            r#"{"account":{"type":"chatgpt","email":"a@b.c","planType":"prolite"},"requiresOpenaiAuth":true}"#,
        );
        assert_eq!(check_login(&chatgpt), Ok(()));
    }

    #[test]
    fn models_are_listed_by_id_and_unknown_ones_name_the_choices() {
        let list = frame(
            r#"{"data":[{"id":"gpt-6.1-sol","model":"gpt-6.1-sol","isDefault":true},{"id":"gpt-6-astra","model":"gpt-6-astra","isDefault":false}],"nextCursor":null}"#,
        );
        let ids = model_ids(&list);
        assert_eq!(ids, ["gpt-6.1-sol", "gpt-6-astra"]);
        assert_eq!(check_model(None, &ids), Ok(()));
        assert_eq!(check_model(Some("gpt-6-astra"), &ids), Ok(()));
        let error = check_model(Some("nope"), &ids).unwrap_err();
        assert!(error.contains("nope") && error.contains("gpt-6.1-sol, gpt-6-astra"));
    }

    #[test]
    fn thread_start_attaches_the_report_server_with_approve_mode() {
        let server = json!({"name": "ralph-worker", "command": "/bin/ralph", "args": ["worker-mcp", "--id", "A"], "env": []});
        let params = thread_start_params(
            Path::new("/w"),
            &Selection {
                model: Some("gpt-6.1-sol".into()),
                effort: None,
            },
            &server,
            &Sandbox::default(),
        );
        assert_eq!(
            params,
            json!({
                "cwd": "/w",
                "model": "gpt-6.1-sol",
                "approvalPolicy": "on-request",
                "approvalsReviewer": "user",
                "config": {"mcp_servers": {"ralph-worker": {
                    "command": "/bin/ralph",
                    "args": ["worker-mcp", "--id", "A"],
                    "required": true,
                    "default_tools_approval_mode": "approve"
                }}, "projects": {"/w": {"trust_level": "trusted"}}}
            })
        );
        assert!(thread_start_params(
            Path::new("/w"),
            &Selection::default(),
            &server,
            &Sandbox::default()
        )
        .get("model")
        .is_none());
        let effort = Selection {
            model: None,
            effort: Some("high".into()),
        };
        let params = thread_start_params(Path::new("/w"), &effort, &server, &Sandbox::default());
        assert_eq!(params["config"]["model_reasoning_effort"], "high");
        assert!(params["config"]["mcp_servers"].is_object());
    }

    fn sandbox_of(mode: Option<SandboxMode>, roots: &[&str]) -> Sandbox {
        Sandbox {
            mode,
            writable_roots: roots.iter().map(PathBuf::from).collect(),
            scratch: None,
        }
    }

    fn resume_record() -> SessionRecord {
        SessionRecord {
            session_id: "t".into(),
            cwd: "/w".into(),
            inbox: "/i".into(),
            store: None,
            model: None,
            effort: None,
            permissions: None,
            scheduled: false,
        }
    }

    #[test]
    fn an_unset_sandbox_omits_the_key_on_start_and_resume() {
        let start = thread_start_params(
            Path::new("/w"),
            &Selection::default(),
            &Value::Null,
            &Sandbox::default(),
        );
        let resume = thread_resume_params(&resume_record(), &Value::Null, &Sandbox::default());
        for params in [start, resume] {
            assert!(params.get("sandbox").is_none());
            assert_eq!(params["approvalPolicy"], "on-request");
            assert_eq!(params["approvalsReviewer"], "user");
        }
    }

    #[test]
    fn each_sandbox_mode_sets_its_string_on_start_and_resume() {
        for (mode, text) in [
            (SandboxMode::ReadOnly, "read-only"),
            (SandboxMode::WorkspaceWrite, "workspace-write"),
            (SandboxMode::DangerFullAccess, "danger-full-access"),
        ] {
            let sandbox = sandbox_of(Some(mode), &[]);
            let start = thread_start_params(
                Path::new("/w"),
                &Selection::default(),
                &Value::Null,
                &sandbox,
            );
            let resume = thread_resume_params(&resume_record(), &Value::Null, &sandbox);
            assert_eq!(start["sandbox"], text);
            assert_eq!(resume["sandbox"], text);
            assert!(start["config"].get("sandbox_workspace_write").is_none());
            assert_eq!(SandboxMode::parse(text), Some(mode));
        }
        assert_eq!(SandboxMode::parse("workspace_write"), None);
    }

    #[test]
    fn writable_roots_apply_only_to_workspace_write() {
        let params_for = |mode| {
            thread_resume_params(
                &resume_record(),
                &Value::Null,
                &sandbox_of(Some(mode), &["/repo/.git"]),
            )
        };
        let write = params_for(SandboxMode::WorkspaceWrite);
        assert_eq!(
            write["config"]["sandbox_workspace_write"],
            json!({"writable_roots": ["/repo/.git"]})
        );
        assert!(write["config"]["projects"].is_object());
        for mode in [SandboxMode::ReadOnly, SandboxMode::DangerFullAccess] {
            let params = params_for(mode);
            assert!(params["config"].get("sandbox_workspace_write").is_none());
        }
        let unset = thread_start_params(
            Path::new("/w"),
            &Selection::default(),
            &Value::Null,
            &sandbox_of(None, &["/repo/.git"]),
        );
        assert!(unset["config"].get("sandbox_workspace_write").is_none());
    }

    #[test]
    fn scheduled_codex_excludes_slash_tmp_and_tmpdir() {
        let sandbox = Sandbox {
            scratch: Some("/r/.git/worktrees/w/ralph-tmp".into()),
            ..sandbox_of(Some(SandboxMode::WorkspaceWrite), &["/r/.git/objects"])
        };
        let start = thread_start_params(
            Path::new("/w"),
            &Selection::default(),
            &Value::Null,
            &sandbox,
        );
        let resume = thread_resume_params(&resume_record(), &Value::Null, &sandbox);
        for params in [start, resume] {
            assert_eq!(
                params["config"]["sandbox_workspace_write"],
                json!({
                    "writable_roots": ["/r/.git/objects"],
                    "exclude_slash_tmp": true,
                    "exclude_tmpdir_env_var": true
                })
            );
            assert_eq!(
                params["config"]["shell_environment_policy"],
                json!({"set": {"TMPDIR": "/r/.git/worktrees/w/ralph-tmp"}})
            );
        }
    }

    #[test]
    fn a_sandbox_without_scratch_keeps_tmp_and_tmpdir() {
        let params = thread_start_params(
            Path::new("/w"),
            &Selection::default(),
            &Value::Null,
            &sandbox_of(Some(SandboxMode::WorkspaceWrite), &["/repo/.git"]),
        );
        assert!(params["config"]["sandbox_workspace_write"]
            .get("exclude_slash_tmp")
            .is_none());
        assert!(params["config"].get("shell_environment_policy").is_none());
    }

    #[test]
    fn thread_resume_reuses_start_params_for_the_saved_thread_without_history() {
        let server = json!({"name": "ralph-worker", "command": "/bin/ralph", "args": ["worker-mcp"], "env": []});
        let record = SessionRecord {
            session_id: "thread-1".into(),
            cwd: "/w".into(),
            inbox: "/i".into(),
            store: Some("/s".into()),
            model: Some("m".into()),
            effort: Some("low".into()),
            permissions: None,
            scheduled: false,
        };
        let params = thread_resume_params(&record, &server, &Sandbox::default());
        let mut expected = thread_start_params(
            Path::new("/w"),
            &record_selection(&record),
            &server,
            &Sandbox::default(),
        );
        expected["threadId"] = json!("thread-1");
        expected["excludeTurns"] = json!(true);
        assert_eq!(params, expected);
        assert_eq!(params["config"]["model_reasoning_effort"], "low");
        assert_eq!(
            params["config"]["mcp_servers"]["ralph-worker"]["required"],
            true
        );
        assert_eq!(params["model"], "m");
        assert_eq!(params["config"]["projects"]["/w"]["trust_level"], "trusted");
    }

    #[test]
    fn turn_start_carries_model_and_effort_only_when_selected() {
        let bare = turn_start_params("t", "hi", &Selection::default());
        assert_eq!(
            bare,
            json!({"threadId": "t", "input": [{"type": "text", "text": "hi"}]})
        );
        let chosen = Selection {
            model: Some("m".into()),
            effort: Some("low".into()),
        };
        let params = turn_start_params("t", "hi", &chosen);
        assert_eq!(
            (params["model"].as_str(), params["effort"].as_str()),
            (Some("m"), Some("low"))
        );
    }

    #[test]
    fn model_list_pages_follow_next_cursor() {
        assert!(model_list_params(None).get("cursor").is_none());
        assert_eq!(model_list_params(Some("c2"))["cursor"], "c2");
        assert_eq!(
            next_cursor(&json!({"data": [], "nextCursor": "c2"})).as_deref(),
            Some("c2")
        );
        assert_eq!(next_cursor(&json!({"data": [], "nextCursor": null})), None);
    }

    #[test]
    fn thread_info_is_read_from_the_thread_start_result() {
        let started = frame(
            r#"{"thread":{"id":"01a1655f-e1b3-7871-93ff-c4273c3bac74","cwd":"/w","status":{"type":"idle"}},"model":"m","reasoningEffort":"high","approvalPolicy":"on-request"}"#,
        );
        assert_eq!(
            decode_thread(&started),
            Some(ThreadInfo {
                id: "01a1655f-e1b3-7871-93ff-c4273c3bac74".into(),
                model: Some("m".into()),
                effort: Some("high".into())
            })
        );
        let bare = decode_thread(&json!({"thread": {"id": "x"}})).unwrap();
        assert_eq!((bare.model, bare.effort), (None, None));
        assert_eq!(decode_thread(&json!({})), None);
    }

    #[test]
    fn startup_waits_for_the_required_server_and_fails_on_its_failure() {
        let mut startup = McpStartup::default();
        assert_eq!(startup.verdict(&["ralph-worker"]), McpVerdict::Waiting);
        for line in [
            r#"{"method":"mcpServer/startupStatus/updated","params":{"threadId":"t","name":"mcptools","status":"failed","error":"x","failureReason":null}}"#,
            r#"{"method":"mcpServer/startupStatus/updated","params":{"threadId":"t","name":"ralph-worker","status":"starting","error":null,"failureReason":null}}"#,
        ] {
            let frame = frame(line);
            startup.observe(frame["method"].as_str().unwrap(), &frame["params"]);
        }
        assert_eq!(startup.verdict(&["ralph-worker"]), McpVerdict::Waiting);
        startup.observe(
            MCP_STARTUP_STATUS,
            &json!({"name": "ralph-worker", "status": "ready", "error": null}),
        );
        assert_eq!(startup.verdict(&["ralph-worker"]), McpVerdict::Ready);
        startup.observe(
            MCP_STARTUP_STATUS,
            &json!({"name": "ralph-worker", "status": "failed", "error": "spawn failed"}),
        );
        assert_eq!(
            startup.verdict(&["ralph-worker"]),
            McpVerdict::Failed {
                server: "ralph-worker".into(),
                detail: "failed: spawn failed".into()
            }
        );
    }
}
