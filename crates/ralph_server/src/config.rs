use crate::invoke::{ASK_PERMISSION_MODE_ENV, CHAT_PERMISSION_MODE_ENV};
use crate::paths;
use crate::warn::warn_once;
use ralph_core::chat::WORKER_QUIET_SECS;
use ralph_core::chat_backend::{memory_slot, MemoryHarness, MemorySlot};
use ralph_core::chat_thinking::ThinkingMode;
use ralph_core::chat_thread::config_root;
use ralph_core::inbox_alert::UnknownFocus;
use ralph_core::worker::{AgyLaunchMode, AgyMode, ClaudeMode, PermissionMode, TicketKeys};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use theme::{DiffTheme, InputTheme, RoleTheme, StatusTheme, ToolTheme, UiTheme};
use toml::Table;

mod agy;
mod capabilities;
mod changes;
mod chat_harness;
mod chat_settings;
mod claude;
mod codex;
mod cursor;
mod empty_submit;
mod env;
#[cfg(test)]
mod hold_progress_tests;
mod layers;
mod mermaid_style;
mod opencode;
mod permissions;
#[cfg(test)]
mod recent_history_tests;
mod redact;
mod redact_shapes;
#[cfg(test)]
mod reset_limits_tests;
#[cfg(test)]
mod resume_summary_tests;
mod rows;
mod schedule;
pub mod theme;
mod usage;
mod web;
mod wire;
mod workers;
pub use agy::AgySection;
pub use capabilities::ChatCapabilitiesSection;
pub use changes::ChangesSection;
pub use chat_harness::{
    claude_model_args, ignored_extras, memory_pass_notes, resolve_chat_model, ChatAgySection,
    ChatClaudeSection, ChatHarness, ChatModel, FxChat,
};
pub use chat_settings::PromptFiles;
pub use claude::ClaudeSection;
pub use codex::{configured_codex, CodexSection};
pub use cursor::CursorSection;
pub use env::{
    env_settings, winning_override, Origin, Setting, CELL_OUTPUT_BYTES_ENV, CELL_OUTPUT_LIMIT_ENV,
    RALPH_NO_BACKGROUND_ENV, RALPH_THEME_ENV, WRAP_WIDTH_ENV,
};
pub use layers::{leaf_sources, Row, Source};
pub use mermaid_style::MermaidStyle;
pub use opencode::OpencodeSection;
use permissions::permission_setting;
pub use permissions::{
    configured_permission_mode, confirm_answer, effective_grants, resolve_agy_permission_mode,
    resolve_permission_mode, save_grants, saved_grants, AgyModeError, ChatPermissionMode,
    ChatPermissionModeError, ClaudeModeSection, PermissionModeError,
    CHAT_AGY_DEFAULT_PERMISSION_MODE, CHAT_DEFAULT_PERMISSION_MODE, GRANTS_FILE,
};
pub use rows::{config_rows, ConfigRow, RowSource};
pub use schedule::ScheduleSection;
pub use usage::{configured_ledger, ledger_path, UsageSection};
pub use web::{parse_ansi_table, WebSection};
pub use wire::WireSection;
pub use workers::{PrProvider, WorkersSection};

#[derive(Debug, PartialEq, Eq)]
pub struct Notice {
    pub key: String,
    pub message: String,
}

const STORE_FALLBACK_KEY: &str = "store-fallback:";

impl Notice {
    pub fn is_store_fallback(&self) -> bool {
        self.key.starts_with(STORE_FALLBACK_KEY)
    }
}

static STORE_LAYER: OnceLock<PathBuf> = OnceLock::new();

pub fn set_store_layer(store: &Path) {
    let _ = STORE_LAYER.set(config_root(store));
}

fn parse_error(path: &Path, source: toml::de::Error) -> ConfigError {
    ConfigError::ParseConfig {
        path: path.display().to_string(),
        source,
    }
}

fn refuse_removed_keys(path: &Path, layer: &Table) -> Result<(), ConfigError> {
    layers::removed_permission_mode(layer).map_or(Ok(()), |section| {
        Err(ConfigError::RemovedPermissionMode {
            path: path.display().to_string(),
            section,
        })
    })
}

pub fn read_layer(path: &Path) -> Result<Table, ConfigError> {
    if !path.exists() {
        return Ok(Table::new());
    }
    let content = fs::read_to_string(path).map_err(|e| ConfigError::ReadConfig {
        path: path.display().to_string(),
        source: e,
    })?;
    let table = content
        .parse::<Table>()
        .map_err(|source| parse_error(path, source))?;
    Ok(match path.parent() {
        Some(dir) => layers::anchor_claude_paths(layers::anchor_chat_paths(table, dir), dir),
        None => table,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("Failed to read config file at {path}: {source}")]
    ReadConfig {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("Failed to parse config file at {path}: {source}")]
    ParseConfig {
        path: String,
        #[source]
        source: toml::de::Error,
    },

    #[error("Failed to serialize config: {0}")]
    SerializeConfig(#[from] toml::ser::Error),

    #[error("Invalid config at {path}: {message}")]
    InvalidWirePrice { path: String, message: String },

    #[error("Invalid config at {path}: {message}")]
    InvalidWorkers { path: String, message: String },

    #[error("Invalid config at {path}: {message}")]
    InvalidUsage { path: String, message: String },

    #[error("Invalid config at {path}: {message}")]
    InvalidWeb { path: String, message: String },

    #[error("Invalid config at {path}: {message}")]
    InvalidMemory { path: String, message: String },

    #[error("Invalid config at {path}: [{section}] permission_mode was removed; set permission_mode in [{section}.claude]")]
    RemovedPermissionMode { path: String, section: &'static str },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub theme: ThemeSection,

    #[serde(default)]
    pub ask: AskSection,

    #[serde(default)]
    pub chat: ChatSection,

    #[serde(default)]
    pub mermaid: MermaidSection,

    #[serde(default)]
    pub cursor: CursorSection,

    #[serde(default)]
    pub agy: AgySection,

    #[serde(default)]
    pub codex: CodexSection,

    #[serde(default)]
    pub claude: ClaudeSection,

    #[serde(default)]
    pub opencode: OpencodeSection,

    #[serde(default)]
    pub changes: ChangesSection,

    #[serde(default)]
    pub wire: WireSection,

    #[serde(default)]
    pub tickets: TicketKeys,

    #[serde(default)]
    pub workers: WorkersSection,

    #[serde(default)]
    pub usage: UsageSection,

    #[serde(default)]
    pub web: WebSection,

    #[serde(default)]
    pub nap: NapSection,

    #[serde(default)]
    pub tag: TagSection,

    #[serde(default)]
    pub schedule: ScheduleSection,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NapSection {
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(default = "default_nap_model")]
    pub model: String,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagSection {
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(default = "default_tag_model")]
    pub model: String,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
}

fn default_nap_model() -> String {
    "haiku".to_string()
}
fn default_tag_model() -> String {
    ralph_core::chat_memory::TAG_MODEL.to_string()
}

impl Default for NapSection {
    fn default() -> Self {
        Self {
            harness: None,
            model: default_nap_model(),
            provider: None,
            effort: None,
        }
    }
}

impl Default for TagSection {
    fn default() -> Self {
        Self {
            harness: None,
            model: default_tag_model(),
            provider: None,
            effort: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MermaidSection {
    #[serde(default = "default_mermaid_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_mermaid_max_rss_mb")]
    pub max_rss_mb: u64,
    #[serde(default = "default_mermaid_max_input_bytes")]
    pub max_input_bytes: usize,
    #[serde(default = "default_mermaid_max_flowchart_edges")]
    pub max_flowchart_edges: usize,
    #[serde(default = "default_mermaid_max_class_relations")]
    pub max_class_relations: usize,
    #[serde(default = "default_mermaid_picture_timeout_ms")]
    pub picture_timeout_ms: u64,
    #[serde(default)]
    pub style: MermaidStyle,
}

fn default_mermaid_timeout_ms() -> u64 {
    500
}

fn default_mermaid_max_rss_mb() -> u64 {
    256
}

fn default_mermaid_max_input_bytes() -> usize {
    1_048_576
}

fn default_mermaid_max_flowchart_edges() -> usize {
    50
}

fn default_mermaid_max_class_relations() -> usize {
    400
}

fn default_mermaid_picture_timeout_ms() -> u64 {
    3000
}

impl Default for MermaidSection {
    fn default() -> Self {
        Self {
            timeout_ms: default_mermaid_timeout_ms(),
            max_rss_mb: default_mermaid_max_rss_mb(),
            max_input_bytes: default_mermaid_max_input_bytes(),
            max_flowchart_edges: default_mermaid_max_flowchart_edges(),
            max_class_relations: default_mermaid_max_class_relations(),
            picture_timeout_ms: default_mermaid_picture_timeout_ms(),
            style: MermaidStyle::default(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AskSection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<toml::Value>,
    #[serde(default)]
    pub claude: ClaudeModeSection,
}

impl AskSection {
    pub fn permissions_setting(&self) -> (PermissionMode, Option<String>) {
        match &self.permissions {
            None => (PermissionMode::Yolo, None),
            value => permission_setting("ask", value.as_ref()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatSection {
    #[serde(default)]
    pub thinking: ThinkingMode,
    #[serde(default)]
    pub harness: ChatHarness,
    #[serde(default)]
    pub fx: FxChat,
    #[serde(default)]
    pub claude: ChatClaudeSection,
    #[serde(default)]
    pub agy: ChatAgySection,
    #[serde(default)]
    pub capabilities: ChatCapabilitiesSection,
    #[serde(default = "default_mcp_servers")]
    pub mcp_servers: Vec<String>,
    #[serde(default)]
    pub skills: Vec<PathBuf>,
    #[serde(default)]
    pub prompt_file: Option<PathBuf>,
    #[serde(default)]
    pub append_prompt_files: Vec<PathBuf>,
    #[serde(default = "default_true")]
    pub project_claude_md: bool,
    #[serde(default)]
    pub user_settings: bool,
    #[serde(default)]
    pub user_claude_md: bool,
    #[serde(default = "default_true")]
    pub tag_entries: bool,
    #[serde(default)]
    pub emphasis: bool,
    #[serde(default)]
    pub emphasis_round: bool,
    #[serde(default)]
    pub emphasis_icons: bool,
    #[serde(default)]
    pub recent_history_tokens: Option<usize>,
    #[serde(default)]
    pub worker_check_secs: Option<u64>,
    #[serde(default)]
    pub keepalive_hours: Option<u64>,
    #[serde(default)]
    pub worker_quiet_secs: Option<toml::Value>,
    #[serde(default)]
    pub reset_turns: Option<toml::Value>,
    #[serde(default)]
    pub reset_tokens: Option<toml::Value>,
    #[serde(default)]
    pub watch_timeout_secs: Option<u64>,
    #[serde(default)]
    pub wrap_width: Option<usize>,
    #[serde(default)]
    pub cell_output_limit: Option<usize>,
    #[serde(default)]
    pub cell_output_bytes: Option<usize>,
    #[serde(default)]
    pub worker_base: Option<String>,
    #[serde(default)]
    pub worktree_dir: Option<String>,
    #[serde(default)]
    pub permissions: Option<toml::Value>,
    #[serde(default = "default_true")]
    pub inbox_alert_sound: bool,
    #[serde(default)]
    pub inbox_alert_notification: bool,
    #[serde(default)]
    pub inbox_alert_unknown_focus: UnknownFocus,
    #[serde(default)]
    pub status_powerline: bool,
    #[serde(default)]
    pub prompt_prefixes: bool,
    #[serde(default = "default_true")]
    pub terminal_status: bool,
    #[serde(default = "default_true")]
    pub terminal_title: bool,
    #[serde(default = "default_true")]
    pub program_resume: bool,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default = "default_true")]
    pub auto_hold: bool,
    #[serde(default = "default_true")]
    pub auto_continue: bool,
    #[serde(default = "default_true")]
    pub hold_progress: bool,
    #[serde(default = "default_true")]
    pub resume_summary: bool,
    #[serde(default = "default_send_it_max_turns")]
    pub send_it_max_turns: u32,
    #[serde(default = "default_send_it_max_usd")]
    pub send_it_max_usd: f64,
    #[serde(default)]
    pub send_it_verify: Option<String>,
    #[serde(default)]
    pub editor: Option<EditorSetting>,
    #[serde(default)]
    pub edit_mode: Option<String>,
    #[serde(default)]
    pub empty_submit: Option<String>,
    #[serde(default)]
    pub empty_prompt: Option<String>,
    #[serde(default)]
    pub view_pager: Option<String>,
    #[serde(default)]
    pub view: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EditorSetting {
    Argv(Vec<String>),
    Invalid(toml::Value),
}

fn default_true() -> bool {
    true
}

fn default_send_it_max_turns() -> u32 {
    15
}

fn default_send_it_max_usd() -> f64 {
    5.0
}

fn default_mcp_servers() -> Vec<String> {
    vec!["mcptools".to_string()]
}

impl Default for ChatSection {
    fn default() -> Self {
        Self {
            thinking: ThinkingMode::default(),
            harness: ChatHarness::default(),
            fx: FxChat::default(),
            claude: ChatClaudeSection::default(),
            agy: ChatAgySection::default(),
            capabilities: ChatCapabilitiesSection::default(),
            mcp_servers: default_mcp_servers(),
            skills: Vec::new(),
            prompt_file: None,
            append_prompt_files: Vec::new(),
            project_claude_md: true,
            user_settings: false,
            user_claude_md: false,
            tag_entries: true,
            emphasis: false,
            emphasis_round: false,
            emphasis_icons: false,
            recent_history_tokens: None,
            worker_check_secs: None,
            keepalive_hours: None,
            worker_quiet_secs: None,
            reset_turns: None,
            reset_tokens: None,
            watch_timeout_secs: None,
            wrap_width: None,
            cell_output_limit: None,
            cell_output_bytes: None,
            worker_base: None,
            worktree_dir: None,
            permissions: None,
            inbox_alert_sound: true,
            inbox_alert_notification: false,
            inbox_alert_unknown_focus: UnknownFocus::Alert,
            status_powerline: false,
            prompt_prefixes: false,
            terminal_status: true,
            terminal_title: true,
            program_resume: true,
            name: None,
            auto_hold: true,
            auto_continue: true,
            hold_progress: true,
            resume_summary: true,
            send_it_max_turns: default_send_it_max_turns(),
            send_it_max_usd: default_send_it_max_usd(),
            send_it_verify: None,
            editor: None,
            edit_mode: None,
            empty_submit: None,
            empty_prompt: None,
            view_pager: None,
            view: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ThemeSection {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,

    #[serde(default)]
    pub no_background: bool,

    #[serde(default)]
    pub assistant: RoleTheme,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentTheme>,

    #[serde(default)]
    pub status: StatusTheme,

    #[serde(default)]
    pub input: InputTheme,

    #[serde(default)]
    pub diff: DiffTheme,

    #[serde(default)]
    pub tools: ToolTheme,

    #[serde(default)]
    pub ui: UiTheme,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AgentTheme {
    Legacy(String),
    Role(RoleTheme),
}

impl ThemeSection {
    pub fn agent(&self) -> RoleTheme {
        match &self.agent {
            None => RoleTheme::default(),
            Some(AgentTheme::Legacy(code)) => RoleTheme {
                code: Some(code.clone()),
                ..RoleTheme::default()
            },
            Some(AgentTheme::Role(role)) => role.clone(),
        }
    }

    pub fn deprecations(&self) -> Vec<String> {
        match &self.agent {
            Some(AgentTheme::Legacy(code)) => vec![format!(
                "[theme] agent = \"{code}\" is deprecated; move it to [theme.agent] code = \"{code}\""
            )],
            _ => Vec::new(),
        }
    }
}

impl AppConfig {
    pub fn chat_permission_mode(
        &self,
        flag: Option<&str>,
        env: Option<&str>,
    ) -> Result<ClaudeMode, PermissionModeError> {
        resolve_permission_mode(
            flag,
            (CHAT_PERMISSION_MODE_ENV, env),
            (
                "chat.claude.permission_mode",
                self.chat.claude.permission_mode.as_deref(),
            ),
            CHAT_DEFAULT_PERMISSION_MODE,
        )
    }

    pub fn chat_agy_permission_mode(
        &self,
        flag: Option<&str>,
        env: Option<&str>,
    ) -> Result<AgyMode, AgyModeError> {
        resolve_agy_permission_mode(
            flag,
            (CHAT_PERMISSION_MODE_ENV, env),
            (
                "chat.agy.permission_mode",
                self.chat.agy.permission_mode.as_deref(),
            ),
            CHAT_AGY_DEFAULT_PERMISSION_MODE,
        )
    }

    pub fn chat_agy_launch(
        &self,
        flag: Option<&str>,
        env: Option<&str>,
    ) -> Result<AgyLaunchMode, AgyModeError> {
        let mode = self.chat_agy_permission_mode(flag, env)?;
        let explicit = flag.is_some() || env.is_some_and(|value| !value.is_empty());
        if !explicit && self.chat.permissions_setting().0 == PermissionMode::Yolo {
            Ok(AgyLaunchMode::Yolo)
        } else {
            Ok(AgyLaunchMode::Interactive(mode))
        }
    }

    pub fn active_chat_permission_mode(
        &self,
        flag: Option<&str>,
        env: Option<&str>,
    ) -> Result<ChatPermissionMode, ChatPermissionModeError> {
        match self.chat.harness {
            ChatHarness::Fx => {
                let explicit = flag.map(|v| ("--permission-mode", v)).or_else(|| {
                    env.filter(|v| !v.is_empty())
                        .map(|v| (CHAT_PERMISSION_MODE_ENV, v))
                });
                match explicit {
                    Some((_, "ask")) => Ok(ChatPermissionMode::Fx(PermissionMode::Ask)),
                    Some((origin, value)) => Err(ChatPermissionModeError::Fx {
                        origin,
                        value: value.to_string(),
                    }),
                    None => Ok(ChatPermissionMode::Fx(self.chat.permissions_setting().0)),
                }
            }
            ChatHarness::Agy => self
                .chat_agy_launch(flag, env)
                .map(ChatPermissionMode::Agy)
                .map_err(ChatPermissionModeError::from),
            ChatHarness::Claude => self
                .chat_permission_mode(flag, env)
                .map(ChatPermissionMode::Claude)
                .map_err(ChatPermissionModeError::from),
        }
    }

    pub fn ask_permission_mode(
        &self,
        flag: Option<&str>,
        env: Option<&str>,
    ) -> Result<ClaudeMode, PermissionModeError> {
        let neutral = match self.ask.permissions_setting().0 {
            PermissionMode::Ask => ClaudeMode::DontAsk,
            PermissionMode::Yolo => ClaudeMode::BypassPermissions,
        };
        resolve_permission_mode(
            flag,
            (ASK_PERMISSION_MODE_ENV, env),
            (
                "ask.claude.permission_mode",
                self.ask.claude.permission_mode.as_deref(),
            ),
            neutral,
        )
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn load() -> Result<Self, ConfigError> {
        let (result, notices) = Self::load_with_notices();
        for notice in &notices {
            warn_once(&notice.key, &notice.message);
        }
        result
    }

    /// `load` without the warnings: the result and the notices it would show.
    /// A caller can tell from `Notice::is_store_fallback` that the store's
    /// config was ignored.
    pub fn load_with_notices() -> (Result<Self, ConfigError>, Vec<Notice>) {
        let store_file = STORE_LAYER.get().map(|dir| dir.join("config.toml"));
        Self::load_from(&config_path(), store_file.as_deref())
    }

    pub fn load_from(
        global: &Path,
        store: Option<&Path>,
    ) -> (Result<Self, ConfigError>, Vec<Notice>) {
        match (Self::load_layers(global, store), store) {
            (Err(error @ ConfigError::RemovedPermissionMode { .. }), _) => (Err(error), Vec::new()),
            (Err(store_error), Some(store_path)) => match Self::load_layers(global, None) {
                Ok(config) => {
                    let notice = Notice {
                        key: format!("{STORE_FALLBACK_KEY}{}", store_path.display()),
                        message: format!(
                            "ignoring store config {}: {store_error}; using the global config only",
                            store_path.display()
                        ),
                    };
                    (Ok(config), vec![notice])
                }
                Err(global_error) => (Err(global_error), Vec::new()),
            },
            (result, _) => (result, Vec::new()),
        }
    }

    pub fn load_layers(global: &Path, store: Option<&Path>) -> Result<Self, ConfigError> {
        let layers = [Some(global), store]
            .into_iter()
            .flatten()
            .map(|path| read_layer(path).map(|table| (path, table)))
            .collect::<Result<Vec<_>, _>>()?;
        layers
            .iter()
            .try_for_each(|(path, layer)| refuse_removed_keys(path, layer))?;
        let merged = layers
            .iter()
            .cloned()
            .fold(Table::new(), |merged, (_, layer)| {
                layers::merge_tables(merged, layer)
            });
        let config = merged.try_into::<Self>().map_err(|source| {
            let culprit = layers.iter().find_map(|(path, layer)| {
                layer.clone().try_into::<Self>().err().map(|e| (*path, e))
            });
            match culprit {
                Some((path, source)) => parse_error(path, source),
                None => {
                    let last = layers.last().map_or(global, |(path, _)| *path);
                    parse_error(last, source)
                }
            }
        })?;
        config.check_values("").or_else(|merged_error| {
            let culprit =
                layers::culprit_path(&layers, global, &merged_error.to_string(), |layer| {
                    let alone = layer.clone().try_into::<Self>().ok()?;
                    alone.check_values("").err().map(|e| e.to_string())
                });
            config.check_values(&culprit.display().to_string())
        })?;
        Ok(config)
    }

    pub fn parse_reporting_unknown(
        content: &str,
        path: &str,
    ) -> Result<(Self, Vec<String>), ConfigError> {
        let parse_error = |source| ConfigError::ParseConfig {
            path: path.to_string(),
            source,
        };
        let table = content.parse::<Table>().map_err(parse_error)?;
        refuse_removed_keys(Path::new(path), &table)?;
        let mut unknown = Vec::new();
        let deserializer = toml::de::Deserializer::parse(content).map_err(parse_error)?;
        let config: Self =
            serde_ignored::deserialize(deserializer, |key| unknown.push(key.to_string()))
                .map_err(parse_error)?;
        Ok((config.validated(path)?, unknown))
    }

    fn check_values(&self, path: &str) -> Result<(), ConfigError> {
        if let Some(message) = chat_harness::harness_error(&self.chat) {
            return Err(ConfigError::InvalidMemory {
                path: path.to_string(),
                message,
            });
        }
        for (name, harness, model, selection) in [
            (
                "nap",
                self.nap_harness(),
                &self.nap.model,
                self.fx_nap_selection(),
            ),
            (
                "tag",
                self.tag_harness(),
                &self.tag.model,
                self.fx_tag_selection(),
            ),
        ] {
            let parsed = match memory_slot(harness) {
                MemorySlot::Ready(parsed) => Some(parsed),
                MemorySlot::NoSlot => continue,
                MemorySlot::Unknown => None,
            };
            let message = if parsed.is_none() {
                Some(format!("{name}.harness must be {}", MemoryHarness::NAMES))
            } else if model.trim().is_empty()
                || model.trim_start().starts_with('-')
                || model.chars().any(char::is_control)
            {
                Some(format!(
                    "{name}.model must be nonempty and must not start with an option"
                ))
            } else if parsed == Some(MemoryHarness::Fx) {
                selection.err()
            } else {
                selection.err().filter(|msg| !msg.contains(".model "))
            };
            if let Some(message) = message {
                return Err(ConfigError::InvalidMemory {
                    path: path.to_string(),
                    message,
                });
            }
        }
        ralph_core::wire::price::validate_price_overrides(&self.wire.prices).map_err(
            |message| ConfigError::InvalidWirePrice {
                path: path.to_string(),
                message,
            },
        )?;
        self.workers
            .validate()
            .map_err(|message| ConfigError::InvalidWorkers {
                path: path.to_string(),
                message,
            })?;
        self.usage
            .validate()
            .map_err(|message| ConfigError::InvalidUsage {
                path: path.to_string(),
                message,
            })?;
        self.web
            .validate()
            .map_err(|message| ConfigError::InvalidWeb {
                path: path.to_string(),
                message,
            })
    }

    fn validated(self, path: &str) -> Result<Self, ConfigError> {
        self.check_values(path)?;
        Ok(self)
    }
}

pub fn config_path() -> PathBuf {
    paths::config_path()
}

pub fn config_dir() -> PathBuf {
    paths::config_dir()
}

#[cfg(test)]
mod agy_mode_tests;
#[cfg(test)]
mod tests;
