use ralph_core::chat_mute::Mute;
use ralph_core::chat_socket::StoreKey;
use ralph_core::serve_remote::RemotePath;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMeta {
    pub store: RemotePath,
    pub store_key: StoreKey,
    pub config_path: RemotePath,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum MuteOp {
    Set { mute: Mute },
    Clear,
    Status,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum HistoryOp {
    Load,
    Append { lines: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum EditOutcome {
    Saved { content: String },
    Unchanged,
    Failed { reason: String },
}
