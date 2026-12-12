use crate::chat::memory::list_threads;
use crate::schedule_store::ScheduleStore;
use crate::watch_store::WatchStore;
use ralph_core::chat_thread::THREADS_DIR;
use ralph_core::schedule_command::{task_rows, TaskRow};
use ralph_core::schedule_request::SCHEDULE_DIR;
use ralph_core::watch_command::{watch_rows, WatchRow};
use ralph_core::watch_store::WATCHES_DIR;
use ralph_core::workers_view::WorkerThread;
use serde::Serialize;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Serialize)]
pub struct ThreadRow<R> {
    pub thread: WorkerThread,
    #[serde(flatten)]
    pub row: R,
}

pub(crate) fn scopes(root: &Path) -> io::Result<Vec<(PathBuf, WorkerThread)>> {
    let mut scopes = vec![(
        root.to_path_buf(),
        WorkerThread {
            name: "main".into(),
            label: "main".into(),
        },
    )];
    scopes.extend(list_threads(root)?.into_iter().map(|info| {
        (
            root.join(THREADS_DIR).join(&info.name),
            WorkerThread {
                name: info.name,
                label: info.label.to_string(),
            },
        )
    }));
    Ok(scopes)
}

pub fn schedule_rows(root: &Path) -> io::Result<Vec<ThreadRow<TaskRow>>> {
    let mut rows = Vec::new();
    for (dir, thread) in scopes(root)? {
        let tasks = ScheduleStore::new(dir.join(SCHEDULE_DIR)).read_all();
        rows.extend(task_rows(&tasks).into_iter().map(|row| ThreadRow {
            thread: thread.clone(),
            row,
        }));
    }
    rows.sort_by(|a, b| {
        (&a.row.at, &a.row.id, &a.thread.name).cmp(&(&b.row.at, &b.row.id, &b.thread.name))
    });
    Ok(rows)
}

pub fn saved_watch_rows(root: &Path) -> io::Result<Vec<ThreadRow<WatchRow>>> {
    let mut rows = Vec::new();
    for (dir, thread) in scopes(root)? {
        let saved = WatchStore::new(dir.join(WATCHES_DIR)).read_all();
        rows.extend(watch_rows(&saved).into_iter().map(|row| ThreadRow {
            thread: thread.clone(),
            row,
        }));
    }
    rows.sort_by(|a, b| {
        (&a.row.started_at, &a.row.id, &a.thread.name).cmp(&(
            &b.row.started_at,
            &b.row.id,
            &b.thread.name,
        ))
    });
    Ok(rows)
}
