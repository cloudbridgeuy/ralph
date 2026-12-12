//! Core event types for stream-JSON parsing.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

use super::types::{
    deserialize_opt_id, MessageId, ModelName, ResultSubtype, SessionId, StopReason, SystemSubtype,
    TerminalReason, ToolCallId, ToolName, ToolOutcome, ToolOutput, ToolResultBody,
};

/// A stream event from Claude CLI's `--output-format stream-json` output.
///
/// Each line of the stream output is a JSON object that deserializes to one of these variants.
/// The `type` field determines which variant is used.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "RawStreamEvent", into = "RawStreamEvent")]
pub enum StreamEvent {
    /// System event containing initialization metadata.
    System(SystemEvent),

    /// Main-thread assistant event containing LLM response with text and/or tool calls.
    Assistant(AssistantEvent),

    /// Main-thread user event containing tool execution results.
    User(UserEvent),

    /// Nested assistant event emitted inside a running subagent (`parent_tool_use_id` present).
    SubagentAssistant {
        parent_tool_use_id: ToolCallId,
        event: AssistantEvent,
    },

    /// Nested user event emitted inside a running subagent (`parent_tool_use_id` present).
    SubagentUser {
        parent_tool_use_id: ToolCallId,
        event: UserEvent,
    },

    /// Result event containing final costs, usage, and duration.
    Result(ResultEvent),
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum RawStreamEvent {
    System(SystemEvent),
    Assistant {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_opt_id"
        )]
        parent_tool_use_id: Option<ToolCallId>,
        message: AssistantMessage,
    },
    User {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_opt_id"
        )]
        parent_tool_use_id: Option<ToolCallId>,
        message: UserMessage,
    },
    Result(ResultEvent),
}

impl From<RawStreamEvent> for StreamEvent {
    fn from(raw: RawStreamEvent) -> Self {
        match raw {
            RawStreamEvent::System(event) => Self::System(event),
            RawStreamEvent::Assistant {
                parent_tool_use_id: Some(parent_tool_use_id),
                message,
            } => Self::SubagentAssistant {
                parent_tool_use_id,
                event: AssistantEvent { message },
            },
            RawStreamEvent::Assistant {
                parent_tool_use_id: None,
                message,
            } => Self::Assistant(AssistantEvent { message }),
            RawStreamEvent::User {
                parent_tool_use_id: Some(parent_tool_use_id),
                message,
            } => Self::SubagentUser {
                parent_tool_use_id,
                event: UserEvent { message },
            },
            RawStreamEvent::User {
                parent_tool_use_id: None,
                message,
            } => Self::User(UserEvent { message }),
            RawStreamEvent::Result(event) => Self::Result(event),
        }
    }
}

impl From<StreamEvent> for RawStreamEvent {
    fn from(event: StreamEvent) -> Self {
        match event {
            StreamEvent::System(sys) => Self::System(sys),
            StreamEvent::Assistant(assistant) => Self::Assistant {
                parent_tool_use_id: None,
                message: assistant.message,
            },
            StreamEvent::User(user) => Self::User {
                parent_tool_use_id: None,
                message: user.message,
            },
            StreamEvent::SubagentAssistant {
                parent_tool_use_id,
                event,
            } => Self::Assistant {
                parent_tool_use_id: Some(parent_tool_use_id),
                message: event.message,
            },
            StreamEvent::SubagentUser {
                parent_tool_use_id,
                event,
            } => Self::User {
                parent_tool_use_id: Some(parent_tool_use_id),
                message: event.message,
            },
            StreamEvent::Result(res) => Self::Result(res),
        }
    }
}

/// System event for session initialization and other system messages.
///
/// The `subtype` field indicates the kind of system event:
/// - `"init"` - Session initialization with session_id and model
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SystemEvent {
    /// The subtype of system event (e.g., "init").
    #[serde(default)]
    pub subtype: Option<SystemSubtype>,

    /// Unique identifier for this Claude session.
    #[serde(default, deserialize_with = "deserialize_opt_id")]
    pub session_id: Option<SessionId>,

    /// The Claude model being used (e.g., "claude-opus-4-5-20251101").
    #[serde(default, deserialize_with = "deserialize_opt_id")]
    pub model: Option<ModelName>,
}

/// Assistant event containing LLM response content.
///
/// Each assistant event represents a message from Claude. The `message` field
/// contains the actual content, which can include text and/or tool use requests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssistantEvent {
    /// The message content from the assistant.
    pub message: AssistantMessage,
}

/// The message payload from an assistant event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssistantMessage {
    /// Unique identifier for this message.
    #[serde(default, deserialize_with = "deserialize_opt_id")]
    pub id: Option<MessageId>,

    /// The content blocks in this message (text, tool_use, etc.).
    #[serde(default)]
    pub content: Vec<ContentBlock>,

    /// The model that generated this response.
    #[serde(default, deserialize_with = "deserialize_opt_id")]
    pub model: Option<ModelName>,

    /// Stop reason for the message (e.g., "end_turn", "tool_use").
    #[serde(default)]
    pub stop_reason: Option<StopReason>,

    #[serde(default)]
    pub usage: Option<Usage>,
}

/// A content block within an assistant message.
///
/// Content can be either text output from Claude or a tool use request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    /// Text content from Claude.
    Text {
        /// The text content.
        text: String,
    },

    /// A tool use request from Claude.
    ToolUse {
        /// Unique identifier for this tool use (used to correlate with results).
        id: ToolCallId,

        /// The name of the tool being invoked.
        name: ToolName,

        /// The input arguments to the tool as a JSON object.
        input: Value,
    },
}

/// User event containing tool execution results.
///
/// After Claude requests a tool use, the tool is executed and the result
/// is sent back as a user event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserEvent {
    /// The message content (typically containing tool results).
    pub message: UserMessage,
}

/// The message payload from a user event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserMessage {
    /// Unique identifier for this message.
    #[serde(default, deserialize_with = "deserialize_opt_id")]
    pub id: Option<MessageId>,

    /// The content blocks in this message (typically tool_result).
    #[serde(default)]
    pub content: Vec<ToolResult>,
}

/// A tool result block within a user message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "RawToolResult", into = "RawToolResult")]
pub struct ToolResult {
    /// The ID of the tool use this result corresponds to.
    pub tool_use_id: Option<ToolCallId>,

    /// Semantic result body (visible output/outcome or hidden tool references).
    pub body: ToolResultBody,
}

impl ToolResult {
    pub fn visible(
        tool_use_id: Option<ToolCallId>,
        outcome: ToolOutcome,
        output: Option<ToolOutput>,
    ) -> Self {
        Self {
            tool_use_id,
            body: ToolResultBody::Visible { outcome, output },
        }
    }

    pub fn is_error(&self) -> bool {
        self.body.is_error()
    }

    pub fn is_hidden(&self) -> bool {
        self.body.is_hidden()
    }

    pub fn output(&self) -> Option<&str> {
        self.body.output()
    }
}

#[derive(Serialize, Deserialize)]
struct RawToolResult {
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    result_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tool_use_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    content: Option<Value>,
    #[serde(default)]
    is_error: bool,
}

impl From<RawToolResult> for ToolResult {
    fn from(raw: RawToolResult) -> Self {
        let tool_use_id = raw.tool_use_id.as_deref().and_then(ToolCallId::parse);
        let only_references = raw.content.as_ref().is_some_and(is_only_references);
        let body = if only_references && !raw.is_error {
            ToolResultBody::HiddenReferences
        } else {
            let outcome = if raw.is_error {
                ToolOutcome::Error
            } else {
                ToolOutcome::Ok
            };
            let output = raw.content.map(result_text).and_then(ToolOutput::new);
            ToolResultBody::Visible { outcome, output }
        };
        Self { tool_use_id, body }
    }
}

impl From<ToolResult> for RawToolResult {
    fn from(result: ToolResult) -> Self {
        let tool_use_id = result.tool_use_id.map(ToolCallId::into_string);
        let (content, is_error) = match result.body {
            ToolResultBody::HiddenReferences => (None, false),
            ToolResultBody::Visible { outcome, output } => (
                output.map(|text| Value::String(text.into_string())),
                outcome.is_error(),
            ),
        };
        Self {
            result_type: Some("tool_result".to_string()),
            tool_use_id,
            content,
            is_error,
        }
    }
}

fn is_reference(part: &Value) -> bool {
    part["type"] == "tool_reference"
}

fn is_only_references(content: &Value) -> bool {
    content
        .as_array()
        .is_some_and(|parts| !parts.is_empty() && parts.iter().all(is_reference))
}

fn result_text(content: Value) -> String {
    let only_references = is_only_references(&content);
    match content {
        Value::String(text) => text,
        Value::Array(parts) => parts
            .iter()
            .filter(|part| only_references || !is_reference(part))
            .map(part_text)
            .collect::<Vec<_>>()
            .join("\n"),
        other => other.to_string(),
    }
}

fn part_text(part: &Value) -> String {
    match (part["text"].as_str(), part["type"].as_str()) {
        (Some(text), _) => text.to_string(),
        (None, kind) => format!("[{}]", kind.unwrap_or("unknown")),
    }
}

/// Result event containing final session costs and usage statistics.
///
/// This event is emitted at the end of a Claude session and contains
/// billing information and token usage metrics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResultEvent {
    /// The subtype of result event (e.g., "success", "error").
    #[serde(default)]
    pub subtype: Option<ResultSubtype>,

    /// Total cost in USD for this session.
    #[serde(default)]
    pub total_cost_usd: Option<f64>,

    /// Alternative field name for total cost.
    #[serde(default)]
    pub cost_usd: Option<f64>,

    /// Duration of the session in milliseconds.
    #[serde(default)]
    pub duration_ms: Option<u64>,

    /// Duration in API time (milliseconds).
    #[serde(default)]
    pub duration_api_ms: Option<u64>,

    /// Token usage statistics.
    #[serde(default)]
    pub usage: Option<Usage>,

    /// Session identifier.
    #[serde(default, deserialize_with = "deserialize_opt_id")]
    pub session_id: Option<SessionId>,

    /// Number of conversation turns.
    #[serde(default)]
    pub num_turns: Option<u32>,

    /// Final result text, if any.
    #[serde(default)]
    pub result: Option<String>,

    #[serde(default)]
    pub terminal_reason: Option<TerminalReason>,

    #[serde(default, rename = "modelUsage")]
    pub model_usage: BTreeMap<ModelName, ModelTotals>,
}

impl ResultEvent {
    /// Get the total cost in USD, checking both field names.
    pub fn get_cost_usd(&self) -> Option<f64> {
        self.total_cost_usd.or(self.cost_usd)
    }
}

/// Token usage statistics for a Claude session.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Usage {
    /// Number of input tokens used.
    #[serde(default)]
    pub input_tokens: u64,

    /// Number of output tokens generated.
    #[serde(default)]
    pub output_tokens: u64,

    /// Number of tokens read from cache (prompt caching).
    #[serde(default)]
    pub cache_read_input_tokens: Option<u64>,

    /// Number of tokens written to cache (prompt caching).
    #[serde(default)]
    pub cache_creation_input_tokens: Option<u64>,

    #[serde(default)]
    pub cache_creation: Option<CacheCreation>,

    #[serde(default)]
    pub output_tokens_details: Option<OutputTokensDetails>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CacheCreation {
    #[serde(default)]
    pub ephemeral_5m_input_tokens: u64,
    #[serde(default)]
    pub ephemeral_1h_input_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct OutputTokensDetails {
    #[serde(default)]
    pub thinking_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ModelTotals {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub cache_creation_input_tokens: u64,
    #[serde(rename = "cacheCreationEphemeral5mInputTokens")]
    pub cache_write_5m: u64,
    #[serde(rename = "cacheCreationEphemeral1hInputTokens")]
    pub cache_write_1h: u64,
    pub thinking_tokens: u64,
}

impl ModelTotals {
    pub fn saturating_sub(&self, other: &ModelTotals) -> ModelTotals {
        ModelTotals {
            input_tokens: self.input_tokens.saturating_sub(other.input_tokens),
            output_tokens: self.output_tokens.saturating_sub(other.output_tokens),
            cache_read_input_tokens: self
                .cache_read_input_tokens
                .saturating_sub(other.cache_read_input_tokens),
            cache_creation_input_tokens: self
                .cache_creation_input_tokens
                .saturating_sub(other.cache_creation_input_tokens),
            cache_write_5m: self.cache_write_5m.saturating_sub(other.cache_write_5m),
            cache_write_1h: self.cache_write_1h.saturating_sub(other.cache_write_1h),
            thinking_tokens: self.thinking_tokens.saturating_sub(other.thinking_tokens),
        }
    }
}

impl From<&Usage> for ModelTotals {
    fn from(usage: &Usage) -> ModelTotals {
        let tiers = usage.cache_creation.clone().unwrap_or_default();
        ModelTotals {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_input_tokens: usage.cache_read_input_tokens.unwrap_or(0),
            cache_creation_input_tokens: usage.cache_creation_input_tokens.unwrap_or(0),
            cache_write_5m: tiers.ephemeral_5m_input_tokens,
            cache_write_1h: tiers.ephemeral_1h_input_tokens,
            thinking_tokens: usage
                .output_tokens_details
                .as_ref()
                .and_then(|details| details.thinking_tokens)
                .unwrap_or(0),
        }
    }
}

impl Usage {
    pub fn context_tokens(&self) -> u64 {
        self.input_tokens
            + self.cache_read_input_tokens.unwrap_or(0)
            + self.cache_creation_input_tokens.unwrap_or(0)
    }
}
