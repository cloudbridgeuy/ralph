use ralph_core::chat_socket::StoreKey;
use ralph_core::serve_remote::RemotePath;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMeta {
    pub store: RemotePath,
    pub store_key: StoreKey,
    pub config_path: RemotePath,
}
