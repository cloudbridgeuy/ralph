use crate::cursor_owner::{signal_group, TERM_GRACE, TERM_POLL};
use crate::process_tree::group_table;
use crate::warn::warn_if_err;
use ralph_core::cursor_leftovers::socket_project_dir;
use ralph_core::worker::{
    cursor_pass_projects, is_worker_server, lsof_socket_paths, worker_server_groups, ServerRow,
};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Instant;

fn held_sockets(pid: u32) -> Vec<String> {
    Command::new("lsof")
        .args(["-nP", "-p", &pid.to_string(), "-a", "-U", "-Fn"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|output| lsof_socket_paths(&String::from_utf8_lossy(&output.stdout)))
        .unwrap_or_default()
}

fn group_running(group: u32) -> bool {
    group_table().iter().any(|row| row.pgid == group)
}

fn stop_group(group: u32) {
    signal_group(group, "TERM");
    let deadline = Instant::now() + TERM_GRACE;
    while Instant::now() < deadline && group_running(group) {
        thread::sleep(TERM_POLL);
    }
    if group_running(group) {
        signal_group(group, "KILL");
    }
}

pub(crate) fn sweep_worker_server(projects_base: &Path, real_worktree: &Path) -> Vec<u32> {
    let Some(socket_dir) = socket_project_dir(projects_base, &real_worktree.to_string_lossy())
    else {
        return Vec::new();
    };
    let table = group_table();
    let rows: Vec<ServerRow> = table
        .iter()
        .filter(|row| is_worker_server(&row.command))
        .map(|row| ServerRow {
            pid: row.pid,
            pgid: row.pgid,
            command: row.command.clone(),
            sockets: held_sockets(row.pid),
        })
        .collect();
    let groups = worker_server_groups(&rows, &table, &socket_dir);
    for group in &groups {
        stop_group(*group);
    }
    groups
}

pub struct CursorPassProjects {
    base: PathBuf,
    real: PathBuf,
    owned: Vec<PathBuf>,
}

impl CursorPassProjects {
    pub fn claim(home: &Path, workspace: &Path) -> std::io::Result<Self> {
        let real = workspace.canonicalize()?;
        let owned = cursor_pass_projects(home, workspace, &real)
            .into_iter()
            .filter(|dir| !dir.exists())
            .collect();
        Ok(Self {
            base: home.join(".cursor/projects"),
            real,
            owned,
        })
    }
}

impl Drop for CursorPassProjects {
    fn drop(&mut self) {
        if !self.owned.iter().any(|dir| dir.exists()) {
            return;
        }
        sweep_worker_server(&self.base, &self.real);
        for dir in self.owned.iter().filter(|dir| dir.exists()) {
            warn_if_err(
                std::fs::remove_dir_all(dir),
                "Failed to remove the cursor pass folder",
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_cursor_pass_removes_its_own_project_and_no_other() {
        let home = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let real = workspace.path().canonicalize().unwrap();
        let claimed = CursorPassProjects::claim(home.path(), workspace.path()).unwrap();
        let owned = cursor_pass_projects(home.path(), workspace.path(), &real);
        let other = home.path().join(".cursor/projects/other");
        for dir in owned.iter().chain([&other]) {
            fs::create_dir_all(dir).unwrap();
        }
        let late = CursorPassProjects::claim(home.path(), workspace.path()).unwrap();
        drop(late);
        assert!(owned.iter().all(|dir| dir.exists()));
        drop(claimed);
        assert!(!owned.iter().any(|dir| dir.exists()));
        assert!(other.exists());
    }
}
