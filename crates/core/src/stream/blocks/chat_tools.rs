use serde::{Deserialize, Serialize};
use std::fmt;
use std::num::NonZeroUsize;

use super::{parse_roster, Roster};

use super::worker_view::{preview, Preview};
use crate::chat_memory::SERVER_NAME;
use crate::chat_stage::{self, Kind, STAGE_ADD};
use crate::stream::{ToolInvocation, ToolName, ToolResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatOp {
    Workers,
    StageAdd,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChatReply {
    Workers { roster: Roster },
    Added { number: StageNumber },
    Detail { op: ChatOp, content: Option<String> },
}

pub fn chat_op(name: &ToolName) -> Option<ChatOp> {
    if name.is_mcp(SERVER_NAME, "workers") {
        Some(ChatOp::Workers)
    } else if name.is_mcp(SERVER_NAME, STAGE_ADD) {
        Some(ChatOp::StageAdd)
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChatCall {
    Workers {
        purpose: Option<Preview>,
    },
    StageAdd {
        kind: Kind,
        reference: Option<Preview>,
        text: Preview,
    },
    InvalidStageAdd,
}

pub fn chat_call(invocation: &ToolInvocation) -> Option<ChatCall> {
    match chat_op(&invocation.name)? {
        ChatOp::Workers => Some(ChatCall::Workers {
            purpose: invocation
                .input
                .get("toolSummary")
                .and_then(|v| v.as_str())
                .and_then(|v| preview(v.to_owned()).ok()),
        }),
        ChatOp::StageAdd => Some(
            chat_stage::parse_add(&invocation.input)
                .ok()
                .and_then(|item| {
                    Some(ChatCall::StageAdd {
                        kind: item.kind,
                        reference: item.reference.map(preview).transpose().ok()?,
                        text: preview(item.text).ok()?,
                    })
                })
                .unwrap_or(ChatCall::InvalidStageAdd),
        ),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StageNumber(NonZeroUsize);

impl fmt::Display for StageNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "s{}", self.0)
    }
}

impl StageNumber {
    fn parse(text: &str) -> Option<Self> {
        let raw = text.strip_prefix('s')?.strip_suffix(" added")?;
        let number = raw.parse::<NonZeroUsize>().ok()?;
        (number.to_string() == raw).then_some(Self(number))
    }
}

pub fn chat_reply(op: ChatOp, result: &ToolResult) -> ChatReply {
    let content = result.output();
    match (op, content, result.is_error()) {
        (ChatOp::Workers, Some(text), false) => {
            parse_roster(text).map(|roster| ChatReply::Workers { roster })
        }
        (ChatOp::StageAdd, Some(text), false) => {
            StageNumber::parse(text).map(|number| ChatReply::Added { number })
        }
        _ => None,
    }
    .unwrap_or_else(|| ChatReply::Detail {
        op,
        content: content.map(str::to_owned),
    })
}
