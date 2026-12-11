//! Text and tool extraction from stream events.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::events::{AssistantEvent, AssistantMessage, ContentBlock};
use super::types::{ToolCallId, ToolName};

/// A tool invocation extracted from an assistant event.
///
/// Represents a single tool call from Claude, containing the tool name,
/// unique ID for correlation with results, and input arguments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolInvocation {
    /// Unique identifier for this tool use (used to correlate with results).
    pub id: ToolCallId,

    /// The name of the tool being invoked (e.g., "Read", "Edit", "Glob").
    pub name: ToolName,

    /// The input arguments to the tool as a JSON object.
    pub input: Value,
}

impl AssistantMessage {
    /// Extract text content from the message.
    ///
    /// Iterates through the `content` array, filters for `ContentBlock::Text` variants,
    /// and concatenates all text fields in order.
    ///
    /// # Returns
    ///
    /// A `String` containing all text content from the message. Returns an empty string
    /// if the message contains no text blocks (e.g., tool-only messages).
    ///
    /// # Example
    ///
    /// ```
    /// use ralph_core::stream::{AssistantMessage, BuiltinTool, ContentBlock, MessageId, ToolCallId, ToolName};
    /// use serde_json::json;
    ///
    /// let message = AssistantMessage {
    ///     id: MessageId::parse("msg_01"),
    ///     content: vec![
    ///         ContentBlock::Text { text: "Hello, ".to_string() },
    ///         ContentBlock::ToolUse {
    ///             id: ToolCallId::parse("toolu_01").unwrap(),
    ///             name: ToolName::Builtin(BuiltinTool::Read),
    ///             input: json!({}),
    ///         },
    ///         ContentBlock::Text { text: "world!".to_string() },
    ///     ],
    ///     model: None,
    ///     stop_reason: None,
    ///     usage: None,
    /// };
    ///
    /// assert_eq!(message.extract_text(), "Hello, world!");
    /// ```
    pub fn extract_text(&self) -> String {
        self.content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                ContentBlock::ToolUse { .. } => None,
            })
            .collect::<Vec<_>>()
            .join("")
    }

    /// Extract tool invocations from the message.
    ///
    /// Iterates through the `content` array, filters for `ContentBlock::ToolUse` variants,
    /// and returns a list of [`ToolInvocation`] structs containing the tool name, ID, and input.
    ///
    /// # Returns
    ///
    /// A `Vec<ToolInvocation>` containing all tool calls from the message. Returns an empty
    /// vector if the message contains no tool use blocks (e.g., text-only messages).
    ///
    /// # Example
    ///
    /// ```
    /// use ralph_core::stream::{AssistantMessage, BuiltinTool, ContentBlock, MessageId, ToolCallId, ToolName};
    /// use serde_json::json;
    ///
    /// let message = AssistantMessage {
    ///     id: MessageId::parse("msg_01"),
    ///     content: vec![
    ///         ContentBlock::Text { text: "Let me read the file.".to_string() },
    ///         ContentBlock::ToolUse {
    ///             id: ToolCallId::parse("toolu_01").unwrap(),
    ///             name: ToolName::Builtin(BuiltinTool::Read),
    ///             input: json!({"file_path": "/src/main.rs"}),
    ///         },
    ///     ],
    ///     model: None,
    ///     stop_reason: None,
    ///     usage: None,
    /// };
    ///
    /// let invocations = message.extract_tool_invocations();
    /// assert_eq!(invocations.len(), 1);
    /// assert_eq!(invocations[0].name, "Read");
    /// assert_eq!(invocations[0].id, "toolu_01");
    /// ```
    pub fn extract_tool_invocations(&self) -> Vec<ToolInvocation> {
        self.content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::ToolUse { id, name, input } => Some(ToolInvocation {
                    id: id.clone(),
                    name: name.clone(),
                    input: input.clone(),
                }),
                ContentBlock::Text { .. } => None,
            })
            .collect()
    }
}

impl AssistantEvent {
    /// Extract text content from the assistant event's message.
    ///
    /// Convenience method that delegates to [`AssistantMessage::extract_text`].
    ///
    /// # Example
    ///
    /// ```
    /// use ralph_core::stream::{AssistantEvent, AssistantMessage, ContentBlock};
    ///
    /// let event = AssistantEvent {
    ///     message: AssistantMessage {
    ///         id: None,
    ///         content: vec![
    ///             ContentBlock::Text { text: "Hello!".to_string() },
    ///         ],
    ///         model: None,
    ///         stop_reason: None,
    ///         usage: None,
    ///     },
    /// };
    ///
    /// assert_eq!(event.extract_text(), "Hello!");
    /// ```
    pub fn extract_text(&self) -> String {
        self.message.extract_text()
    }

    /// Extract tool invocations from the assistant event's message.
    ///
    /// Convenience method that delegates to [`AssistantMessage::extract_tool_invocations`].
    ///
    /// # Example
    ///
    /// ```
    /// use ralph_core::stream::{AssistantEvent, AssistantMessage, BuiltinTool, ContentBlock, ToolCallId, ToolName};
    /// use serde_json::json;
    ///
    /// let event = AssistantEvent {
    ///     message: AssistantMessage {
    ///         id: None,
    ///         content: vec![
    ///             ContentBlock::ToolUse {
    ///                 id: ToolCallId::parse("toolu_01").unwrap(),
    ///                 name: ToolName::Builtin(BuiltinTool::Glob),
    ///                 input: json!({"pattern": "*.rs"}),
    ///             },
    ///         ],
    ///         model: None,
    ///         stop_reason: None,
    ///         usage: None,
    ///     },
    /// };
    ///
    /// let invocations = event.extract_tool_invocations();
    /// assert_eq!(invocations.len(), 1);
    /// assert_eq!(invocations[0].name, "Glob");
    /// ```
    pub fn extract_tool_invocations(&self) -> Vec<ToolInvocation> {
        self.message.extract_tool_invocations()
    }
}
