use super::clients::{write_frame, Writer};
use super::Host;
use ralph_core::chat_process::SessionKey;
use ralph_core::diff_command::{remote_diff_command, validate_remote_diff_args, DiffTarget};
use ralph_core::serve_remote::{chunk_utf8, BlobChunk};
use ralph_server::chat::changes::resolve_diff;
use ralph_server::chat::serve_proto::ServerMsg;
use ralph_server::config::AppConfig;
use ralph_server::tool_path::tool_command;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

const MAX_DIFF_BYTES: usize = 16 * 1024 * 1024;

pub(super) fn run_diff(
    host: &Host,
    key: &SessionKey,
    target: DiffTarget,
    id: u64,
    writer: &Writer,
) -> io::Result<ServerMsg> {
    let Some(open) = host.sessions.get(key) else {
        return Ok(ServerMsg::Error {
            message: format!("{key} is not open"),
        });
    };
    let (store, cwd) = (open.store.clone(), open.cwd.clone());
    drop(open);
    diff_in(&store, &cwd, target, |chunk| {
        write_frame(writer, id, &ServerMsg::BlobChunk(chunk))
    })
}

pub(crate) fn diff_in(
    store: &Path,
    cwd: &Path,
    target: DiffTarget,
    mut emit: impl FnMut(BlobChunk) -> io::Result<()>,
) -> io::Result<ServerMsg> {
    if let Err(message) = validate_remote_diff_args(target.extra_args()) {
        return Ok(ServerMsg::Error { message });
    }
    let diff_args = AppConfig::load()
        .map(|cfg| cfg.changes.diff_args)
        .unwrap_or_default();
    if let Err(message) = validate_remote_diff_args(&diff_args) {
        return Ok(ServerMsg::Error { message });
    }
    match target {
        DiffTarget::Now(extra) => {
            let output = run_git_diff(cwd, &[], &diff_args, &extra, |_| {});
            stream_diff(output, None, &mut emit)
        }
        DiffTarget::Range { scope, extra } => match resolve_diff(store, cwd, scope) {
            Ok((snapshotter, range, note)) => {
                let revs: Vec<String> = std::iter::once(range.from).chain(range.to).collect();
                let output = run_git_diff(cwd, &revs, &diff_args, &extra, |cmd| {
                    snapshotter.side_env(cmd);
                });
                stream_diff(output, note.map(str::to_string), &mut emit)
            }
            Err(message) => Ok(ServerMsg::Error { message }),
        },
    }
}

fn run_git_diff(
    cwd: &Path,
    revs: &[String],
    diff_args: &[String],
    extra: &[String],
    configure: impl FnOnce(&mut Command),
) -> Result<Vec<u8>, String> {
    let argv = remote_diff_command(revs, diff_args, extra);
    let Some((program, args)) = argv.split_first() else {
        return Err("git diff command is empty".to_string());
    };
    let mut command = tool_command(program);
    command
        .current_dir(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure(&mut command);
    let out = command
        .output()
        .map_err(|error| format!("failed to run git diff: {error}"))?;
    if !out.status.success() && out.stdout.is_empty() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !stderr.is_empty() {
            return Err(stderr);
        }
        return Err(format!("git diff exited with {}", out.status));
    }
    Ok(out.stdout)
}

fn stream_diff(
    output: Result<Vec<u8>, String>,
    mut note: Option<String>,
    emit: &mut impl FnMut(BlobChunk) -> io::Result<()>,
) -> io::Result<ServerMsg> {
    let bytes = match output {
        Ok(bytes) => bytes,
        Err(message) => return Ok(ServerMsg::Error { message }),
    };
    if bytes.is_empty() {
        return Ok(ServerMsg::DiffDone { note, empty: true });
    }
    let (slice, truncated) = match bytes.len() > MAX_DIFF_BYTES {
        true => (&bytes[..MAX_DIFF_BYTES], true),
        false => (bytes.as_slice(), false),
    };
    let text = String::from_utf8_lossy(slice);
    for chunk in chunk_utf8(&text) {
        emit(chunk)?;
    }
    if truncated {
        let extra = format!("diff truncated at {} MiB", MAX_DIFF_BYTES / (1024 * 1024));
        note = Some(match note {
            Some(prev) => format!("{prev}\n{extra}"),
            None => extra,
        });
    }
    Ok(ServerMsg::DiffDone { note, empty: false })
}
