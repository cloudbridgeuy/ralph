use super::clients::{write_frame, Writer};
use super::Host;
use crate::chat::view;
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_view::ViewPath;
use ralph_core::serve_remote::{chunk_utf8, BlobChunk, RemotePath};
use ralph_server::chat::serve_proto::ServerMsg;
use ralph_server::disk_files::resolve as resolve_tilde;
use ralph_server::paths::absolute_from;
use std::io;
use std::path::{Path, PathBuf};

pub(super) fn run_view(
    host: &Host,
    key: &SessionKey,
    path: &ViewPath,
    id: u64,
    writer: &Writer,
) -> io::Result<ServerMsg> {
    let Some(open) = host.sessions.get(key) else {
        return Ok(ServerMsg::Error {
            message: format!("{key} is not open"),
        });
    };
    let cwd = open.cwd.clone();
    drop(open);
    view_in(&cwd, path, |chunk| {
        write_frame(writer, id, &ServerMsg::BlobChunk(chunk))
    })
}

pub(crate) fn view_in(
    cwd: &Path,
    path: &ViewPath,
    mut emit: impl FnMut(BlobChunk) -> io::Result<()>,
) -> io::Result<ServerMsg> {
    let resolved = resolve_on_server(cwd, path.as_str());
    let viewed = match view::load(&resolved) {
        Ok(viewed) => viewed,
        Err(message) => return Ok(ServerMsg::Error { message }),
    };
    let shown = match RemotePath::from_path(&viewed.file) {
        Ok(shown) => shown,
        Err(message) => return Ok(ServerMsg::Error { message }),
    };
    let parent = viewed
        .file
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(cwd);
    let base_dir = match RemotePath::from_path(parent) {
        Ok(dir) => dir,
        Err(message) => return Ok(ServerMsg::Error { message }),
    };
    for chunk in chunk_utf8(&viewed.text) {
        emit(chunk)?;
    }
    Ok(ServerMsg::ViewDone { shown, base_dir })
}

pub(crate) fn resolve_on_server(cwd: &Path, raw: &str) -> PathBuf {
    if raw == "~" || raw.starts_with("~/") {
        resolve_tilde(raw)
    } else {
        absolute_from(Path::new(raw), cwd)
    }
}
