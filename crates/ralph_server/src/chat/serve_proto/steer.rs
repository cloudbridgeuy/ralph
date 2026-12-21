use ralph_core::chat_pair::PairId;
use ralph_core::chat_switch::SwitchRequest;
use ralph_core::chat_thread::ThreadRef;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "to", rename_all = "snake_case")]
pub enum SteerTo {
    Main,
    Thread { name: ThreadRef },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "refused", rename_all = "snake_case")]
pub enum SteerRefused {
    #[error("no prompt pane holds pair {pair}")]
    NoPrompt { pair: PairId },
    #[error("{reason}")]
    NotAttached { reason: String },
}

impl From<SteerTo> for SwitchRequest {
    fn from(to: SteerTo) -> Self {
        match to {
            SteerTo::Main => Self::Main,
            SteerTo::Thread { name } => Self::Thread(name),
        }
    }
}
