use super::Store;
use crate::chat::fork::read_meta;
use crate::chat::thread::thread_dir;
use crate::worker_mcp::Inbox;
use crate::workers::{canonical_store, running_workers_in, tmux_listing};
use ralph_core::chat_status::live_ids;
use ralph_core::chat_thread::{AutoMode, ThreadId, ThreadMeta, THREADS_DIR};
use ralph_core::chat_thread_log::{parse_tombstones, Tombstone, DROPPED_FILE};
use ralph_core::chat_thread_table::{sort_rows, ThreadRow, ThreadState};
use ralph_core::worker::INBOX_DIR;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ThreadMark {
    pub closed: bool,
    pub auto: Option<AutoMode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadsSnapshot {
    pub rows: Vec<ThreadRow>,
    pub marks: BTreeMap<String, ThreadMark>,
    pub head_messages: usize,
    pub tombstones: Vec<Tombstone>,
}

pub fn thread_rows(store: &Path) -> io::Result<ThreadsSnapshot> {
    let head_messages = Store::new(store.to_path_buf()).log_len()?;
    let listing = tmux_listing();
    let mut rows = Vec::new();
    let mut marks = BTreeMap::new();
    for (name, meta) in live_threads(store)? {
        rows.push(row_of(store, &listing, &name, &meta)?);
        marks.insert(name.to_string(), mark_of(&meta));
    }
    sort_rows(&mut rows);
    Ok(ThreadsSnapshot {
        rows,
        marks,
        head_messages,
        tombstones: tombstones(store),
    })
}

fn live_threads(store: &Path) -> io::Result<Vec<(ThreadId, ThreadMeta)>> {
    let entries = match fs::read_dir(store.join(THREADS_DIR)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    Ok(entries
        .filter_map(|entry| ThreadId::parse(entry.ok()?.file_name().to_str()?).ok())
        .filter_map(|name| {
            let meta = read_meta(&thread_dir(store, &name)).ok()?;
            Some((name, meta))
        })
        .collect())
}

fn row_of(
    store: &Path,
    listing: &str,
    name: &ThreadId,
    meta: &ThreadMeta,
) -> io::Result<ThreadRow> {
    let dir = thread_dir(store, name);
    Ok(ThreadRow {
        id: name.to_string(),
        name: meta.label(name).to_string(),
        state: state_of(meta),
        base: meta.base,
        created: meta.created.clone(),
        active: log_mtime(&dir),
        messages: Store::new(dir.clone()).log_len()?,
        workers: live_ids(&running_workers_in(listing, &canonical_store(dir.clone()))).len(),
        unread: Inbox::new(dir.join(INBOX_DIR)).unread_count()?,
    })
}

fn mark_of(meta: &ThreadMeta) -> ThreadMark {
    ThreadMark {
        closed: meta.closed,
        auto: meta.auto,
    }
}

fn state_of(meta: &ThreadMeta) -> ThreadState {
    match (&meta.merged, &meta.parked) {
        (Some(merged), _) => ThreadState::Merged(merged.at.clone()),
        (None, Some(parked)) => ThreadState::Parked(parked.at.clone()),
        (None, None) => ThreadState::Open,
    }
}

fn log_mtime(dir: &Path) -> Option<String> {
    let modified = fs::metadata(dir.join("log.jsonl")).ok()?.modified().ok()?;
    Some(chrono::DateTime::<chrono::Utc>::from(modified).to_rfc3339())
}

fn tombstones(store: &Path) -> Vec<Tombstone> {
    let text = fs::read_to_string(store.join(THREADS_DIR).join(DROPPED_FILE)).unwrap_or_default();
    parse_tombstones(&text)
}

#[cfg(test)]
mod tests;
