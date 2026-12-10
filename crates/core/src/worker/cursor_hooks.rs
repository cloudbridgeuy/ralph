use super::{
    inside, shell_quote, BlockedContent, PermissionOption, Unattended, ALLOW_ONCE,
    UNATTENDED_REFUSAL,
};
use crate::chat_socket::{runtime_dir_name, StoreKey};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

const SHELL_EVENT: &str = "beforeShellExecution";
const MCP_EVENT: &str = "beforeMCPExecution";
const PRE_TOOL_EVENT: &str = "preToolUse";
const FILE_WRITE_TOOLS: [&str; 2] = ["Write", "Delete"];
const CURSOR_DIR: &str = ".cursor";
const BRIDGE_ARGS: &str = " hook-bridge --socket ";
const DENY: &str = "deny";
pub const BRIDGE_TIMEOUT: Duration = Duration::from_secs(120);
const CURSOR_HOOK_TIMEOUT_SECS: u64 = 150;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum HookEvent {
    #[serde(rename = "beforeShellExecution")]
    BeforeShellExecution,
    #[serde(rename = "beforeMCPExecution")]
    BeforeMcpExecution,
    #[serde(rename = "preToolUse")]
    PreToolUse,
}

impl HookEvent {
    fn subject(event: Option<Self>) -> &'static str {
        match event {
            Some(Self::BeforeShellExecution) => "shell command",
            Some(Self::BeforeMcpExecution) => "MCP call",
            Some(Self::PreToolUse) => "tool call",
            None => "hook call",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct HookInput {
    pub hook_event_name: HookEvent,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub tool_name: String,
    #[serde(default)]
    pub tool_input: Value,
    #[serde(default)]
    pub mcp_server_name: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub conversation_id: String,
    #[serde(default)]
    pub generation_id: String,
    #[serde(default)]
    pub tool_use_id: String,
    #[serde(default)]
    pub workspace_roots: Vec<PathBuf>,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub cursor_version: String,
}

pub fn bridge_hook_command(exe: &Path, socket: &Path) -> String {
    format!(
        "{}{BRIDGE_ARGS}{}",
        shell_quote(&exe.to_string_lossy()),
        shell_quote(&socket.to_string_lossy())
    )
}

fn is_bridge_entry(entry: &Value) -> bool {
    entry["command"]
        .as_str()
        .is_some_and(|command| command.contains(BRIDGE_ARGS))
}

fn without_bridge(entries: &Value) -> Vec<Value> {
    entries
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| !is_bridge_entry(entry))
        .cloned()
        .collect()
}

fn bridge_events(scheduled: bool) -> &'static [&'static str] {
    if scheduled {
        &[SHELL_EVENT, MCP_EVENT, PRE_TOOL_EVENT]
    } else {
        &[SHELL_EVENT]
    }
}

pub fn add_bridge_hook(existing: Option<&str>, command: &str, scheduled: bool) -> String {
    let mut config = existing
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    if config.get("version").is_none() {
        config["version"] = json!(1);
    }
    if !config["hooks"].is_object() {
        config["hooks"] = json!({});
    }
    for event in bridge_events(scheduled) {
        let mut entries = without_bridge(&config["hooks"][*event]);
        entries.push(json!({
            "command": command,
            "timeout": CURSOR_HOOK_TIMEOUT_SECS,
            "failClosed": true,
        }));
        config["hooks"][*event] = Value::Array(entries);
    }
    config.to_string()
}

pub fn remove_bridge_hook(existing: &str) -> String {
    let Ok(mut config) = serde_json::from_str::<Value>(existing) else {
        return existing.to_string();
    };
    let Some(hooks) = config["hooks"].as_object_mut() else {
        return existing.to_string();
    };
    let mut changed = false;
    for event in bridge_events(true) {
        let Some(entries) = hooks.get(*event).filter(|entries| entries.is_array()) else {
            continue;
        };
        let kept = without_bridge(entries);
        if kept.is_empty() {
            hooks.remove(*event);
        } else {
            hooks.insert((*event).to_string(), Value::Array(kept));
        }
        changed = true;
    }
    if !changed {
        return existing.to_string();
    }
    config.to_string()
}

pub fn parse_hook_input(text: &str) -> Result<HookInput, String> {
    let input: HookInput =
        serde_json::from_str(text).map_err(|e| format!("unreadable cursor hook input: {e}"))?;
    let missing = match input.hook_event_name {
        HookEvent::BeforeShellExecution => input.command.is_empty().then_some("command"),
        HookEvent::BeforeMcpExecution | HookEvent::PreToolUse => {
            input.tool_name.is_empty().then_some("tool_name")
        }
    };
    missing.map_or(Ok(input), |field| {
        Err(format!(
            "unreadable cursor hook input: missing field `{field}`"
        ))
    })
}

fn pre_tool_allowed(input: &HookInput, path: &str) -> bool {
    !FILE_WRITE_TOOLS.contains(&input.tool_name.as_str())
        || input.workspace_roots.first().is_some_and(|root| {
            let target = root.join(&input.cwd).join(path);
            inside(&target, root) && !inside(&target, &root.join(CURSOR_DIR))
        })
}

fn pre_tool_call(input: &HookInput) -> PreToolCall {
    let path = input.tool_input["file_path"].as_str().unwrap_or_default();
    PreToolCall {
        tool: input.tool_name.clone(),
        path: path.to_string(),
        allowed: pre_tool_allowed(input, path),
    }
}

pub fn bridge_ask(input: HookInput) -> BridgeAsk {
    let pre_tool = (input.hook_event_name == HookEvent::PreToolUse).then(|| pre_tool_call(&input));
    let mcp = (input.hook_event_name == HookEvent::BeforeMcpExecution).then_some(McpCall {
        server: input.mcp_server_name,
        tool: input.tool_name,
    });
    BridgeAsk {
        tool_use_id: input.tool_use_id,
        command: input.command,
        mcp,
        pre_tool,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookOutcome {
    Answered(String),
    RefusedUnattended,
    TimedOut,
    BridgeGone(String),
    BadInput(String),
}

pub fn hook_options() -> Vec<PermissionOption> {
    let option = |id: &str, name: &str, kind: &str| PermissionOption {
        option_id: id.to_string(),
        name: name.to_string(),
        kind: kind.to_string(),
    };
    vec![
        option(ALLOW_ONCE, "Allow once", "allow_once"),
        option(DENY, "Deny", "reject_once"),
    ]
}

fn deny_reason(outcome: &HookOutcome) -> Option<String> {
    match outcome {
        HookOutcome::Answered(option) if option == ALLOW_ONCE => None,
        HookOutcome::Answered(_) => Some("the person denied it".to_string()),
        HookOutcome::RefusedUnattended => Some(UNATTENDED_REFUSAL.to_string()),
        HookOutcome::TimedOut => Some(format!("no answer within {} s", BRIDGE_TIMEOUT.as_secs())),
        HookOutcome::BridgeGone(error) => {
            Some(format!("the ralph permission bridge failed: {error}"))
        }
        HookOutcome::BadInput(error) => Some(format!("unreadable hook input: {error}")),
    }
}

pub fn hook_output(outcome: &HookOutcome, event: Option<HookEvent>) -> String {
    let subject = HookEvent::subject(event);
    match deny_reason(outcome) {
        None => json!({ "permission": "allow" }),
        Some(reason) => json!({
            "permission": DENY,
            "user_message": format!("ralph denied this {subject}: {reason}."),
            "agent_message": format!(
                "ralph denied this {subject}: {reason}. Do not retry it; say in your reply what you needed it for."
            ),
        }),
    }
    .to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeAsk {
    pub tool_use_id: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<McpCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pre_tool: Option<PreToolCall>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreToolCall {
    pub tool: String,
    pub path: String,
    pub allowed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpCall {
    pub server: String,
    pub tool: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum BridgeAnswer {
    Chosen { option_id: String },
    RefusedUnattended,
}

impl From<Unattended<'_>> for BridgeAnswer {
    fn from(verdict: Unattended<'_>) -> Self {
        match verdict {
            Unattended::Allow(option) => Self::Chosen {
                option_id: option.option_id.clone(),
            },
            Unattended::Deny(_) | Unattended::Cancel => Self::RefusedUnattended,
        }
    }
}

pub fn hook_request_id(tool_use_id: &str, counter: u64) -> String {
    match tool_use_id.trim() {
        "" => format!("hook-{counter}"),
        id => id.to_string(),
    }
}

pub fn read_outcome(read: io::Result<String>) -> HookOutcome {
    match read {
        Ok(line) if line.trim().is_empty() => {
            HookOutcome::BridgeGone("the worker closed the bridge without an answer".to_string())
        }
        Ok(line) => serde_json::from_str::<BridgeAnswer>(line.trim()).map_or_else(
            |e| HookOutcome::BridgeGone(format!("unreadable bridge answer: {e}")),
            |answer| match answer {
                BridgeAnswer::Chosen { option_id } => HookOutcome::Answered(option_id),
                BridgeAnswer::RefusedUnattended => HookOutcome::RefusedUnattended,
            },
        ),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) =>
        {
            HookOutcome::TimedOut
        }
        Err(e) => HookOutcome::BridgeGone(e.to_string()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeWait {
    Wait,
    GiveUp,
}

pub fn bridge_wait(elapsed: Duration, hook_connected: bool) -> BridgeWait {
    if hook_connected && elapsed < BRIDGE_TIMEOUT {
        BridgeWait::Wait
    } else {
        BridgeWait::GiveUp
    }
}

pub fn hook_content(request_id: &str, ask: &BridgeAsk) -> BlockedContent {
    let (tool, summary) = match (&ask.pre_tool, &ask.mcp) {
        (Some(call), _) => ("file", format!("{} {}", call.tool, call.path)),
        (None, Some(call)) => ("mcp", format!("{} {}", call.server, call.tool)),
        (None, None) => ("shell", ask.command.clone()),
    };
    BlockedContent {
        request_id: request_id.to_string(),
        tool: tool.to_string(),
        summary,
        options: hook_options(),
        pending: Vec::new(),
    }
}

pub fn hook_socket_name(key: &StoreKey, pid: u32, serial: u64) -> String {
    format!("{}-hook-{serial}.sock", runtime_dir_name(key, pid))
}
