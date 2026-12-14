use super::clients::{write_frame, Writer};
use super::Host;
use crate::chat::view;
use ralph_core::attachment::{file_name, parse_image, MAX_IMAGE_BYTES};
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_view::ViewPath;
use ralph_core::serve_remote::{chunk_bytes, chunk_utf8, BlobChunk, RemotePath, Sha256Hex};
use ralph_core::worker::ATTACHMENTS_DIR;
use ralph_server::chat::serve_proto::{AttachmentMsg, ServerMsg};
use ralph_server::disk_files::resolve as resolve_tilde;
use ralph_server::paths::absolute_from;
use std::fs;
use std::io::{self, Read, Write};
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

pub(super) fn run_read_image(
    host: &Host,
    key: &SessionKey,
    path: &RemotePath,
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
    read_image_in(&cwd, path, |chunk| {
        write_frame(writer, id, &ServerMsg::BlobChunk(chunk))
    })
}

pub(crate) fn read_image_in(
    cwd: &Path,
    path: &RemotePath,
    mut emit: impl FnMut(BlobChunk) -> io::Result<()>,
) -> io::Result<ServerMsg> {
    let resolved = resolve_on_server(cwd, path.as_str());
    let mut bytes = Vec::new();
    let limit = (MAX_IMAGE_BYTES + 1) as u64;
    let file = match fs::File::open(&resolved) {
        Ok(file) => file,
        Err(error) => {
            return Ok(ServerMsg::Error {
                message: format!("Cannot read image {}: {error}", resolved.display()),
            });
        }
    };
    if let Err(error) = file.take(limit).read_to_end(&mut bytes) {
        return Ok(ServerMsg::Error {
            message: format!("Cannot read image {}: {error}", resolved.display()),
        });
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return Ok(ServerMsg::Error {
            message: format!(
                "Image {} is over the {MAX_IMAGE_BYTES} byte limit",
                resolved.display()
            ),
        });
    }
    let shown_path = fs::canonicalize(&resolved)
        .or_else(|_| std::path::absolute(&resolved))
        .unwrap_or(resolved);
    let shown = match RemotePath::from_path(&shown_path) {
        Ok(shown) => shown,
        Err(message) => return Ok(ServerMsg::Error { message }),
    };
    for chunk in chunk_bytes(&bytes) {
        emit(chunk)?;
    }
    Ok(ServerMsg::ImageDone { shown })
}

pub(crate) struct UploadState {
    store: PathBuf,
    expected_bytes: usize,
    expected_sha256: Sha256Hex,
    data: Vec<u8>,
}

pub(super) fn run_attachment(
    host: &Host,
    key: Option<&SessionKey>,
    upload: &mut Option<UploadState>,
    msg: AttachmentMsg,
) -> ServerMsg {
    match msg {
        AttachmentMsg::Begin { bytes, sha256, .. } => {
            let Some(key) = key else {
                *upload = None;
                return ServerMsg::Error {
                    message: "session is not open".to_string(),
                };
            };
            let Some(open) = host.sessions.get(key) else {
                *upload = None;
                return ServerMsg::Error {
                    message: format!("{key} is not open"),
                };
            };
            let store = open.store.clone();
            drop(open);
            begin_upload(&store, bytes, sha256, upload)
        }
        other => step_upload(upload, other),
    }
}

pub(crate) fn begin_upload(
    store: &Path,
    bytes: usize,
    sha256: Sha256Hex,
    upload: &mut Option<UploadState>,
) -> ServerMsg {
    if bytes == 0 || bytes > MAX_IMAGE_BYTES {
        *upload = None;
        return ServerMsg::Error {
            message: format!("image is {bytes} bytes, limit is {MAX_IMAGE_BYTES}"),
        };
    }
    *upload = Some(UploadState {
        store: store.to_path_buf(),
        expected_bytes: bytes,
        expected_sha256: sha256,
        data: Vec::with_capacity(bytes.min(256 * 1024)),
    });
    ServerMsg::Done {
        message: String::new(),
    }
}

pub(crate) fn step_upload(upload: &mut Option<UploadState>, msg: AttachmentMsg) -> ServerMsg {
    match msg {
        AttachmentMsg::Begin { .. } => ServerMsg::Error {
            message: "upload already started".to_string(),
        },
        AttachmentMsg::Chunk { data_b64 } => {
            let Some(state) = upload.as_mut() else {
                return ServerMsg::Error {
                    message: "no attachment upload in progress".to_string(),
                };
            };
            let decoded = match BlobChunk::Base64(data_b64).decode_bytes() {
                Ok(bytes) => bytes,
                Err(message) => {
                    *upload = None;
                    return ServerMsg::Error { message };
                }
            };
            if state.data.len().saturating_add(decoded.len()) > state.expected_bytes {
                *upload = None;
                return ServerMsg::Error {
                    message: "attachment upload exceeded declared size".to_string(),
                };
            }
            state.data.extend_from_slice(&decoded);
            ServerMsg::Done {
                message: String::new(),
            }
        }
        AttachmentMsg::Commit => {
            let Some(state) = upload.take() else {
                return ServerMsg::Error {
                    message: "no attachment upload in progress".to_string(),
                };
            };
            commit_upload(state)
        }
    }
}

fn commit_upload(state: UploadState) -> ServerMsg {
    if state.data.len() != state.expected_bytes {
        return ServerMsg::Error {
            message: format!(
                "attachment size mismatch: got {} bytes, expected {}",
                state.data.len(),
                state.expected_bytes
            ),
        };
    }
    let actual_sha = Sha256Hex::of_bytes(&state.data);
    if actual_sha != state.expected_sha256 {
        return ServerMsg::Error {
            message: "attachment sha256 mismatch".to_string(),
        };
    }
    let raw = state.data;
    let image = match parse_image(raw.clone()) {
        Ok(image) => image,
        Err(error) => {
            return ServerMsg::Error {
                message: format!("invalid attachment image: {error}"),
            };
        }
    };
    let dir = state.store.join(ATTACHMENTS_DIR);
    if let Err(error) = fs::create_dir_all(&dir) {
        return ServerMsg::Error {
            message: format!("could not create attachments dir: {error}"),
        };
    }
    let dest = dir.join(file_name(&image));
    if let Err(error) = write_atomic(&dir, &dest, &raw) {
        return ServerMsg::Error {
            message: format!("could not save attachment: {error}"),
        };
    }
    match RemotePath::from_path(&dest) {
        Ok(path) => ServerMsg::Attachment { path },
        Err(message) => ServerMsg::Error { message },
    }
}

fn write_atomic(dir: &Path, dest: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(dest).map_err(|err| err.error)?;
    Ok(())
}
