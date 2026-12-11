use super::read_optional;
use crate::chat::thread::thread_dir;
use ralph_core::chat_memory::{parse_log, parse_tree, tree_within, Entry, Tree};
use ralph_core::chat_thread::{ThreadId, ThreadLabel, ThreadMeta, THREADS_DIR, THREAD_FILE};
use std::fs;
use std::io;
use std::path::Path;

pub struct Peek {
    pub entries: Vec<Entry>,
    pub tree: Tree,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadInfo {
    pub name: String,
    pub label: ThreadLabel,
    pub parked: bool,
    pub merged: bool,
}

pub fn peek(dir: &Path) -> io::Result<Peek> {
    if !dir.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no chat store at {}", dir.display()),
        ));
    }
    let log = read_optional(&dir.join("log.jsonl"))?;
    let tree = read_optional(&dir.join("tree.jsonl"))?;
    let (entries, _) = parse_log(&log);
    let (tree, _) = parse_tree(&tree);
    let tree = tree_within(&tree, entries.len());
    Ok(Peek { entries, tree })
}

fn read_thread_meta(dir: &Path) -> Option<ThreadMeta> {
    if !fs::symlink_metadata(dir).ok()?.is_dir() {
        return None;
    }
    let path = dir.join(THREAD_FILE);
    if !fs::symlink_metadata(&path).ok()?.is_file() {
        return None;
    }
    let bytes = read_optional(&path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn thread_exists(main: &Path, name: &ThreadId) -> bool {
    if !fs::symlink_metadata(main.join(THREADS_DIR)).is_ok_and(|m| m.is_dir()) {
        return false;
    }
    read_thread_meta(&thread_dir(main, name)).is_some()
}

pub fn list_threads(main: &Path) -> io::Result<Vec<ThreadInfo>> {
    let path = main.join(THREADS_DIR);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_symlink() => return Ok(Vec::new()),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    }
    let items = fs::read_dir(path)?;
    let mut threads = Vec::new();
    for item in items {
        let item = item?;
        let Some(name) = item.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let Ok(id) = ThreadId::parse(&name) else {
            continue;
        };
        let Some(meta) = read_thread_meta(&item.path()) else {
            continue;
        };
        threads.push(ThreadInfo {
            label: meta.label(&id),
            name,
            parked: meta.parked.is_some(),
            merged: meta.merged.is_some(),
        });
    }
    threads.sort_by(|a, b| {
        (a.label.as_str(), a.name.as_str()).cmp(&(b.label.as_str(), b.name.as_str()))
    });
    Ok(threads)
}
