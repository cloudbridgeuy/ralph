use super::open::OpenSession;
use super::Host;
use crate::chat::mute::{read_mute, write_root_mute};
use crate::chat::recap::unpushed_commits_in;
use crate::chat::rerender::reprint_of;
use chrono::Utc;
use ralph_core::chat_mute::{live, mute_path};
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_recap::{extract_recap, live_count};
use ralph_core::chat_socket::{StoreKey, MAX_FRAME_BYTES};
use ralph_core::chat_thread::{config_root, Accepts, ThreadId, ThreadRef};
use ralph_core::chat_thread_cmd::{OpenOpts, ThreadOp};
use ralph_core::serve_remote::RemotePath;
use ralph_server::chat::memory::Store;
use ralph_server::chat::serve_proto::{encode_frame, HistoryOp, MuteOp, ServerMsg, SessionMeta};
use ralph_server::chat::thread::{find, rows as thread_rows};
use ralph_server::workers::running_workers;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::num::NonZeroUsize;
use std::path::Path;

const HISTORY_FILE: &str = "history.txt";
const HISTORY_LIMIT: usize = 1000;
const NEWLINE_ESCAPE: &str = "<\\n>";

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

pub(super) fn recap(host: &Host, key: &SessionKey) -> ServerMsg {
    let Some(open) = host.sessions.get(key) else {
        return ServerMsg::Error {
            message: format!("{key} is not open"),
        };
    };
    recap_for(&open)
}

pub(super) fn recap_for(open: &OpenSession) -> ServerMsg {
    let Ok((entries, _)) = Store::new(open.store.clone()).load_log_quiet() else {
        return ServerMsg::Recap { data: None };
    };
    if entries.is_empty() {
        return ServerMsg::Recap { data: None };
    }
    let workers = live_count(&running_workers(&open.store));
    let unpushed = unpushed_commits_in(&open.cwd).unwrap_or(0);
    ServerMsg::Recap {
        data: extract_recap(&entries, workers, unpushed),
    }
}

pub(super) fn reprint(host: &Host, key: &SessionKey, nth: NonZeroUsize) -> ServerMsg {
    let Some(open) = host.sessions.get(key) else {
        return ServerMsg::Error {
            message: format!("{key} is not open"),
        };
    };
    reprint_for(&open.store, nth)
}

pub(crate) fn reprint_for(store: &Path, nth: NonZeroUsize) -> ServerMsg {
    match reprint_of(nth.get(), store) {
        Ok(reprint) => {
            let reply = ServerMsg::Reprint { reprint };
            let length = encode_frame(u64::MAX, &reply).len();
            if length > MAX_FRAME_BYTES {
                return ServerMsg::Error {
                    message: format!(
                        "{length} byte reprint reply is over the {MAX_FRAME_BYTES} byte frame limit"
                    ),
                };
            }
            reply
        }
        Err(message) => ServerMsg::Error { message },
    }
}

pub(super) fn history(host: &Host, key: &SessionKey, op: HistoryOp) -> ServerMsg {
    let Some(open) = host.sessions.get(key) else {
        return ServerMsg::Error {
            message: format!("{key} is not open"),
        };
    };
    history_for(&open.store, op)
}

pub(crate) fn history_for(store: &Path, op: HistoryOp) -> ServerMsg {
    let path = store.join(HISTORY_FILE);
    match op {
        HistoryOp::Load => match load_history_lines(&path) {
            Ok(lines) => ServerMsg::History { lines },
            Err(error) => ServerMsg::Error {
                message: format!("Could not read history: {error}"),
            },
        },
        HistoryOp::Append { lines } => match append_history_lines(&path, &lines) {
            Ok(()) => ServerMsg::History { lines: Vec::new() },
            Err(error) => ServerMsg::Error {
                message: format!("Could not save history: {error}"),
            },
        },
    }
}

fn load_history_lines(path: &Path) -> std::io::Result<Vec<String>> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let budget = MAX_FRAME_BYTES / 2;
    let mut kept = Vec::new();
    let mut used = 0usize;
    for line in raw.lines().rev().take(HISTORY_LIMIT) {
        if line.is_empty() {
            continue;
        }
        let decoded = line.replace(NEWLINE_ESCAPE, "\n");
        let cost = decoded.len() + 8;
        if used + cost > budget {
            break;
        }
        used += cost;
        kept.push(decoded);
    }
    kept.reverse();
    Ok(kept)
}

fn append_history_lines(path: &Path, lines: &[String]) -> std::io::Result<()> {
    let entries: Vec<String> = lines
        .iter()
        .filter(|line| !line.is_empty())
        .map(|line| line.replace('\n', NEWLINE_ESCAPE))
        .collect();
    if entries.is_empty() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    for entry in entries {
        writeln!(file, "{entry}")?;
    }
    Ok(())
}

pub(super) fn threads(host: &Host) -> ServerMsg {
    ServerMsg::Threads {
        rows: thread_rows(&config_root(&host.store_dir)),
    }
}

pub(super) fn session_meta(host: &Host) -> Option<SessionMeta> {
    let (config_path, skills) = host.sessions.get(&SessionKey::Main).map_or_else(
        || (ralph_server::config::config_path(), Vec::new()),
        |open| {
            let skills = open.session.turn.skills.iter();
            (
                open.global_config.clone(),
                skills.map(|skill| skill.name.clone()).collect(),
            )
        },
    );
    Some(SessionMeta {
        store: RemotePath::from_path(&host.store_dir).ok()?,
        store_key: StoreKey::of(&host.store_dir),
        config_path: RemotePath::from_path(&config_path).ok()?,
        skills,
    })
}

pub(super) fn resolve_op(store: &Path, op: &ThreadOp) -> Result<ThreadOp<ThreadId>, String> {
    let main = config_root(store);
    let lookup = |typed: &ThreadRef, accepts: Accepts| {
        find(&main, typed, accepts).map_err(|e| e.to_string())
    };
    match op {
        ThreadOp::Ls { merged } => Ok(ThreadOp::Ls { merged: *merged }),
        ThreadOp::Pull(name) => lookup(name, Accepts::OPEN).map(ThreadOp::Pull),
        ThreadOp::Park(name) => lookup(name, Accepts::OPEN).map(ThreadOp::Park),
        ThreadOp::Revive(name) => lookup(name, Accepts::PARKED).map(ThreadOp::Revive),
        ThreadOp::Drop(name) => lookup(name, Accepts::OPEN_OR_PARKED).map(ThreadOp::Drop),
        ThreadOp::Merge { name, view } => {
            lookup(name, Accepts::OPEN).map(|name| ThreadOp::Merge { name, view: *view })
        }
        ThreadOp::Open(opts) => lookup(&opts.name, Accepts::OPEN).map(|name| {
            ThreadOp::Open(OpenOpts {
                name,
                new: opts.new,
                auto: opts.auto,
                model: opts.model.clone(),
            })
        }),
    }
}
