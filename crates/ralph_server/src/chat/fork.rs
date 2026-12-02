use crate::chat::memory::Store;
use crate::warn::warn;
use ralph_core::chat_memory::{view, ViewSplit};
use ralph_core::chat_thread::{
    fork_of, parse_meta, thread_split, unreadable_thread_line, ThreadId, ThreadMeta,
    MAIN_PREFIX_LINES, THREAD_FILE,
};
use std::fs;
use std::io;
use std::path::Path;

pub struct Fork {
    pub main: Store,
    pub name: ThreadId,
    pub meta: ThreadMeta,
}

pub fn open_fork(store: &Path) -> Result<Option<Fork>, String> {
    let Some((main, name)) = fork_of(store) else {
        return Ok(None);
    };
    let meta = read_meta(store).map_err(|e| unreadable_thread_line(&name, &e))?;
    Ok(Some(Fork {
        main: Store::new(main),
        name,
        meta,
    }))
}

pub fn fork_view(fork: &Fork, own: ViewSplit) -> io::Result<ViewSplit> {
    let (entries, tree) = fork.main.load()?;
    let base = fork.meta.base.min(entries.len());
    let prefix = view(&entries[..base], &tree, MAIN_PREFIX_LINES);
    Ok(thread_split(prefix, fork.meta.base, &fork.name, own))
}

pub fn read_meta(dir: &Path) -> io::Result<ThreadMeta> {
    let text = fs::read_to_string(dir.join(THREAD_FILE))?;
    let (meta, warning) = parse_meta(&text).map_err(io::Error::other)?;
    if let Some(reason) = warning {
        let id = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown");
        warn(format!(
            "thread {id}: invalid name in {THREAD_FILE} ({reason}); using id instead"
        ));
    }
    Ok(meta)
}
