use crate::chat::mute::{read_mute, write_root_mute};
use chrono::Utc;
use ralph_core::chat_mute::{live, mute_path};
use ralph_server::chat::serve_proto::{MuteOp, ServerMsg};
use std::path::Path;

pub(crate) fn mute(store_dir: &Path, op: MuteOp) -> ServerMsg {
    let now = Utc::now();
    let path = mute_path(store_dir);
    let before = read_mute(&path, now);
    let after = match op {
        MuteOp::Set { mute } => live(Some(mute), now),
        MuteOp::Clear => None,
        MuteOp::Status => before,
    };
    if let Err(error) = write_root_mute(store_dir, before, after) {
        return ServerMsg::Error {
            message: format!("Could not save mute: {error}"),
        };
    }
    ServerMsg::Mute {
        mute: after,
        was_muted: before.is_some(),
    }
}
