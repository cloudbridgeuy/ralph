//! Stream-JSON event types for Claude CLI output parsing.
//!
//! This module defines Rust types that correspond to Claude CLI's `--output-format stream-json`
//! output. The events are newline-delimited JSON (NDJSON) that describe the LLM conversation
//! including system initialization, assistant responses, tool interactions, and final results.
//!
//! # Event Types
//!
//! - [`StreamEvent::System`] - Session initialization with metadata
//! - [`StreamEvent::Assistant`] - LLM responses containing text and/or tool calls
//! - [`StreamEvent::User`] - Tool execution results
//! - [`StreamEvent::Result`] - Final costs, usage, and duration
//!
//! # Example
//!
//! ```
//! use ralph_core::stream::{SessionId, StreamEvent};
//!
//! let json = r#"{"type":"system","subtype":"init","session_id":"abc-123","model":"claude-opus-4-5"}"#;
//! let event: StreamEvent = serde_json::from_str(json).unwrap();
//!
//! match event {
//!     StreamEvent::System(sys) => {
//!         assert_eq!(sys.session_id, SessionId::parse("abc-123"));
//!     }
//!     _ => panic!("Expected system event"),
//! }
//! ```

pub mod blocks;
mod costs;
mod events;
mod extraction;
mod input;
mod metadata;
mod parsing;
mod types;

#[cfg(test)]
mod tests;

// Re-export all public types and functions
pub use costs::{extract_costs_from_events, extract_costs_from_events_or_default, IterationCosts};
pub use events::{
    AssistantEvent, AssistantMessage, ContentBlock, ModelTotals, OutputTokensDetails, ResultEvent,
    StreamEvent, SystemEvent, ToolResult, Usage, UserEvent, UserMessage,
};
pub use extraction::ToolInvocation;
pub use input::{interrupt_line, user_line};
pub use metadata::{
    extract_metadata_from_events, extract_metadata_from_events_or_default, IterationMetadata,
};
pub use parsing::{
    is_main_assistant_line, parse_stream_line, parse_stream_output, result_is_error, ParsedLine,
    StreamParser,
};
pub use types::{
    BuiltinTool, MessageId, ModelName, ResultSubtype, SessionId, StopReason, SubagentName,
    SystemSubtype, TerminalReason, ToolCallId, ToolName, ToolOutcome, ToolOutput, ToolResultBody,
};

// Re-export chunk types for convenience
pub use crate::chunk::{parse_chunks, parse_chunks_with_heuristics, ChunkType, ParsedChunk};
