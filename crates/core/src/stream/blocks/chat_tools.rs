use serde::{Deserialize, Serialize};

use crate::chat_memory::SERVER_NAME;
use crate::chat_stage::STAGE_ADD;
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
