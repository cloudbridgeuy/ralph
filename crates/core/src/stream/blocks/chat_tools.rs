use serde::{Deserialize, Serialize};

use super::worker_view::{preview, Preview};
use crate::chat_memory::SERVER_NAME;
use crate::chat_stage::{self, Kind, STAGE_ADD};
use crate::stream::ToolInvocation;
use crate::stream::ToolName;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatOp {
    Workers,
    StageAdd,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChatReply {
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
