//! Domain value types for stream-JSON and ACP event boundaries.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::borrow::{Borrow, Cow};
use std::fmt;

macro_rules! impl_str_wrapper_traits {
    ($name:ident) => {
        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
            pub fn into_string(self) -> String {
                self.0
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }
        impl Borrow<str> for $name {
            fn borrow(&self) -> &str {
                &self.0
            }
        }
        impl PartialEq<str> for $name {
            fn eq(&self, other: &str) -> bool {
                self.0 == other
            }
        }
        impl PartialEq<&str> for $name {
            fn eq(&self, other: &&str) -> bool {
                self.0 == *other
            }
        }
    };
}

pub(super) trait NonEmptyId: Sized {
    fn parse_non_empty(raw: &str) -> Option<Self>;
}

pub(super) fn deserialize_opt_id<'de, D: Deserializer<'de>, T: NonEmptyId>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    Ok(Option::<String>::deserialize(deserializer)?.and_then(|raw| T::parse_non_empty(&raw)))
}

macro_rules! non_empty_id {
    ($(#[$meta:meta])* $name:ident, $label:literal) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
        #[serde(transparent)]
        pub struct $name(String);
        impl $name {
            pub fn parse(raw: &str) -> Option<Self> {
                (!raw.is_empty()).then(|| Self(raw.to_string()))
            }
        }
        impl NonEmptyId for $name {
            fn parse_non_empty(raw: &str) -> Option<Self> {
                Self::parse(raw)
            }
        }
        impl_str_wrapper_traits!($name);
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let raw = String::deserialize(deserializer)?;
                Self::parse(&raw)
                    .ok_or_else(|| serde::de::Error::custom(concat!($label, " must not be empty")))
            }
        }
    };
}

non_empty_id!(/// Unique identifier correlating a tool invocation with its result.
    ToolCallId, "tool call id");
non_empty_id!(/// Unique identifier for an assistant or user message.
    MessageId, "message id");
non_empty_id!(/// Unique identifier for a CLI session.
    SessionId, "session id");
non_empty_id!(/// Model identifier reported by the harness.
    ModelName, "model name");
non_empty_id!(/// Non-empty subagent type, role label, or recipient identifier.
    SubagentName, "subagent name");

impl SubagentName {
    pub fn fallback() -> Self {
        Self("subagent".to_string())
    }
}

/// Non-empty text payload returned by a tool execution.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct ToolOutput(String);

impl ToolOutput {
    pub fn new(text: impl Into<String>) -> Option<Self> {
        let text = text.into();
        (!text.is_empty()).then_some(Self(text))
    }
}

impl_str_wrapper_traits!(ToolOutput);

/// Whether a tool execution succeeded or returned an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolOutcome {
    Ok,
    Error,
}

impl ToolOutcome {
    pub fn is_error(self) -> bool {
        matches!(self, Self::Error)
    }
}

/// Semantic body of a tool result, making hidden+error unrepresentable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolResultBody {
    Visible {
        outcome: ToolOutcome,
        output: Option<ToolOutput>,
    },
    HiddenReferences,
}

impl ToolResultBody {
    pub fn is_error(&self) -> bool {
        matches!(
            self,
            Self::Visible {
                outcome: ToolOutcome::Error,
                ..
            }
        )
    }

    pub fn is_hidden(&self) -> bool {
        matches!(self, Self::HiddenReferences)
    }

    pub fn output(&self) -> Option<&str> {
        match self {
            Self::Visible { output, .. } => output.as_ref().map(ToolOutput::as_str),
            Self::HiddenReferences => None,
        }
    }
}

macro_rules! builtin_tools {
    ($($variant:ident => $wire:literal),+ $(,)?) => {
        /// Known built-in tools with dedicated rendering or snapshot behavior.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum BuiltinTool {
            $($variant,)+
        }
        impl BuiltinTool {
            pub fn parse(raw: &str) -> Option<Self> {
                match raw {
                    $($wire => Some(Self::$variant),)+
                    _ => None,
                }
            }
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $wire,)+
                }
            }
        }
        impl fmt::Display for BuiltinTool {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

builtin_tools! {
    Bash => "Bash",
    Read => "Read",
    Edit => "Edit",
    Write => "Write",
    Glob => "Glob",
    Grep => "Grep",
    TodoWrite => "TodoWrite",
    WebFetch => "WebFetch",
    Agent => "Agent",
    Task => "Task",
    NotebookEdit => "NotebookEdit",
}

/// Parsed tool identifier across Claude stream-json and ACP wire formats.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ToolName {
    Builtin(BuiltinTool),
    Mcp { server: String, tool: String },
    Other(String),
}

impl ToolName {
    pub fn parse_wire(raw: &str) -> Self {
        if let Some(builtin) = BuiltinTool::parse(raw) {
            return Self::Builtin(builtin);
        }
        if let Some((server, tool)) = raw
            .strip_prefix("mcp__")
            .and_then(|rest| rest.split_once("__"))
            .filter(|(server, tool)| !server.is_empty() && !tool.is_empty())
        {
            return Self::Mcp {
                server: server.to_string(),
                tool: tool.to_string(),
            };
        }
        Self::Other(raw.to_string())
    }

    pub fn from_acp(raw: &str) -> Self {
        if let Some((server, tool)) = raw
            .strip_prefix("mcp_")
            .and_then(|rest| rest.split_once('_'))
            .filter(|(server, tool)| !server.is_empty() && !tool.is_empty())
        {
            return Self::Mcp {
                server: server.to_string(),
                tool: tool.to_string(),
            };
        }
        Self::parse_wire(raw)
    }

    pub fn as_wire_name(&self) -> Cow<'_, str> {
        match self {
            Self::Builtin(builtin) => Cow::Borrowed(builtin.as_str()),
            Self::Mcp { server, tool } => Cow::Owned(format!("mcp__{server}__{tool}")),
            Self::Other(raw) => Cow::Borrowed(raw),
        }
    }

    pub fn is_mcp(&self, server: &str, tool: &str) -> bool {
        matches!(self, Self::Mcp { server: s, tool: t } if s == server && t == tool)
    }
}

impl fmt::Display for ToolName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.as_wire_name())
    }
}

impl PartialEq<str> for ToolName {
    fn eq(&self, other: &str) -> bool {
        self.as_wire_name() == other
    }
}

impl PartialEq<&str> for ToolName {
    fn eq(&self, other: &&str) -> bool {
        self.as_wire_name() == *other
    }
}

impl Serialize for ToolName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.as_wire_name())
    }
}

impl<'de> Deserialize<'de> for ToolName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::parse_wire(&String::deserialize(deserializer)?))
    }
}

macro_rules! open_str_enum {
    ($(#[$meta:meta])* pub enum $name:ident { $($variant:ident => $wire:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub enum $name {
            $($variant,)+
            Other(String),
        }
        impl $name {
            pub fn parse(raw: &str) -> Self {
                match raw {
                    $($wire => Self::$variant,)+
                    other => Self::Other(other.to_string()),
                }
            }
            pub fn as_str(&self) -> &str {
                match self {
                    $(Self::$variant => $wire,)+
                    Self::Other(raw) => raw,
                }
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
        impl PartialEq<&str> for $name {
            fn eq(&self, other: &&str) -> bool {
                self.as_str() == *other
            }
        }
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                Ok(Self::parse(&String::deserialize(deserializer)?))
            }
        }
    };
}

open_str_enum! {
    /// Subtype of a [`super::SystemEvent`].
    pub enum SystemSubtype { Init => "init" }
}
open_str_enum! {
    /// Subtype of a [`super::ResultEvent`].
    pub enum ResultSubtype {
        Success => "success",
        Error => "error",
        ErrorMaxTurns => "error_max_turns",
        ErrorDuringExecution => "error_during_execution",
    }
}
open_str_enum! {
    /// Message or ACP turn stop reason.
    pub enum StopReason {
        EndTurn => "end_turn",
        ToolUse => "tool_use",
        MaxTokens => "max_tokens",
        StopSequence => "stop_sequence",
        MaxTurnRequests => "max_turn_requests",
        Refusal => "refusal",
        Cancelled => "cancelled",
    }
}
open_str_enum! {
    /// Session-level termination reason on [`super::ResultEvent`] and [`super::IterationCosts`].
    pub enum TerminalReason {
        Completed => "completed",
        BlockingLimit => "blocking_limit",
        EndTurn => "end_turn",
        MaxTokens => "max_tokens",
        MaxTurnRequests => "max_turn_requests",
        Refusal => "refusal",
        Cancelled => "cancelled",
    }
}

impl From<&StopReason> for TerminalReason {
    fn from(reason: &StopReason) -> Self {
        Self::parse(reason.as_str())
    }
}
