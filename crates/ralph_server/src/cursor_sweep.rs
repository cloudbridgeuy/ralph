use crate::cursor_owner::{signal_group, TERM_GRACE, TERM_POLL};
use crate::process_tree::group_table;
use crate::warn::{warn, warn_if_err};
use ralph_core::cursor_leftovers::{chats_dir, socket_project_dir};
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
        .inspect_err(|error| {
            warn(format!(
                "Failed to list the sockets of process {pid}: {error}"
            ))
        })
        .map(|output| lsof_socket_paths(&String::from_utf8_lossy(&output.stdout)))
        .unwrap_or_default()
}

fn group_running(group: u32) -> bool {
    group_table().iter().any(|row| row.pgid == group)
}

fn signal_stops(group: u32, signal: &str) -> bool {
    signal_group(group, signal);
    let deadline = Instant::now() + TERM_GRACE;
    while Instant::now() < deadline && group_running(group) {
        thread::sleep(TERM_POLL);
    }
    !group_running(group)
}

fn stop_group(group: u32) {
    if !signal_stops(group, "TERM") && !signal_stops(group, "KILL") {
        warn(format!(
            "Failed to stop the cursor worker-server group {group}"
        ));
    }
}

pub(crate) fn sweep_worker_server(projects_base: &Path, real_worktree: &Path) -> Vec<u32> {
    socket_project_dir(projects_base, &real_worktree.to_string_lossy())
        .map(|socket_dir| stop_servers(&[socket_dir]))
        .unwrap_or_default()
}

fn stop_servers(socket_dirs: &[PathBuf]) -> Vec<u32> {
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
    let groups: Vec<u32> = socket_dirs
        .iter()
        .flat_map(|socket_dir| worker_server_groups(&rows, &table, socket_dir))
        .collect();
    for group in &groups {
        stop_group(*group);
    }
    groups
}

pub struct CursorPassLeftovers {
    projects: Vec<PathBuf>,
    chats: Option<PathBuf>,
}

impl CursorPassLeftovers {
    pub fn claim(home: &Path, workspace: &Path) -> std::io::Result<Self> {
        let real = workspace.canonicalize()?;
        let chats = chats_dir(&home.join(".cursor/chats"), &real.to_string_lossy());
        Ok(Self {
            projects: cursor_pass_projects(home, workspace, &real)
                .into_iter()
                .filter(|dir| !dir.exists())
                .collect(),
            chats: Some(chats).filter(|dir| !dir.exists()),
        })
    }
}

impl Drop for CursorPassLeftovers {
    fn drop(&mut self) {
        stop_servers(&self.projects);
        for dir in self
            .projects
            .iter()
            .chain(&self.chats)
            .filter(|dir| dir.exists())
        {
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
        let claimed = CursorPassLeftovers::claim(home.path(), workspace.path()).unwrap();
        let owned = cursor_pass_projects(home.path(), workspace.path(), &real);
        let other = home.path().join(".cursor/projects/other");
        for dir in owned.iter().chain([&other]) {
            fs::create_dir_all(dir).unwrap();
        }
        let late = CursorPassLeftovers::claim(home.path(), workspace.path()).unwrap();
        drop(late);
        assert!(owned.iter().all(|dir| dir.exists()));
        drop(claimed);
        assert!(!owned.iter().any(|dir| dir.exists()));
        assert!(other.exists());
    }

    #[test]
    fn a_cursor_pass_removes_its_own_chats_and_no_other() {
        let home = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let real = workspace.path().canonicalize().unwrap();
        let chats = home.path().join(".cursor/chats");
        let mine = chats_dir(&chats, &real.to_string_lossy());
        let other = chats_dir(&chats, "/p/other");
        let claimed = CursorPassLeftovers::claim(home.path(), workspace.path()).unwrap();
        for dir in [&mine, &other] {
            fs::create_dir_all(dir.join("chat")).unwrap();
        }
        drop(CursorPassLeftovers::claim(home.path(), workspace.path()).unwrap());
        assert!(mine.exists());
        drop(claimed);
        assert!(!mine.exists());
        assert!(other.exists());
    }

    #[cfg(target_os = "macos")]
    mod servers {
        use super::*;
        use std::os::fd::OwnedFd;
        use std::os::unix::net::UnixListener;
        use std::os::unix::process::{CommandExt, ExitStatusExt};
        use std::process::Child;
        use std::sync::{Mutex, PoisonError};

        const TERM: i32 = 15;
        const KILL: i32 = 9;

        static START: Mutex<()> = Mutex::new(());

        fn start_server(socket_dir: &Path) -> Child {
            fs::create_dir_all(socket_dir).unwrap();
            let _bind_to_spawn = START.lock().unwrap_or_else(PoisonError::into_inner);
            let listener = UnixListener::bind(socket_dir.join("worker.sock")).unwrap();
            Command::new("/bin/sh")
                .arg0("/u/cursor-agent/versions/1/node")
                .args(["-c", "sleep 10; :", "worker-server"])
                .stdin(Stdio::from(OwnedFd::from(listener)))
                .process_group(0)
                .spawn()
                .unwrap()
        }

        fn signal_that_ended(
            workspace: &Path,
            spelled: &Path,
            before_drop: impl FnOnce(&Path),
        ) -> Option<i32> {
            let home = tempfile::tempdir_in("/tmp").unwrap();
            let base = home.path().join(".cursor/projects");
            let claimed = CursorPassLeftovers::claim(home.path(), workspace).unwrap();
            let socket_dir = socket_project_dir(&base, &spelled.to_string_lossy()).unwrap();
            let mut server = start_server(&socket_dir);
            before_drop(&socket_dir);
            let group = server.id();
            let ended = thread::spawn(move || server.wait().unwrap().signal());
            drop(claimed);
            if spelled != workspace {
                signal_group(group, "KILL");
            }
            ended.join().unwrap()
        }

        #[test]
        fn a_cursor_pass_stops_the_server_named_after_the_workspace_as_given() {
            let dir = tempfile::tempdir().unwrap();
            assert_ne!(dir.path(), dir.path().canonicalize().unwrap());
            assert_eq!(
                signal_that_ended(dir.path(), dir.path(), |_| {}),
                Some(TERM)
            );
        }

        #[test]
        fn a_cursor_pass_stops_its_server_when_its_folder_is_already_gone() {
            let dir = tempfile::tempdir().unwrap();
            let ended = signal_that_ended(dir.path(), dir.path(), |socket_dir| {
                fs::remove_dir_all(socket_dir).unwrap();
            });
            assert_eq!(ended, Some(TERM));
        }

        #[test]
        fn a_cursor_pass_leaves_the_server_of_another_workspace() {
            let dir = tempfile::tempdir().unwrap();
            let other = tempfile::tempdir().unwrap();
            assert_eq!(
                signal_that_ended(dir.path(), other.path(), |_| {}),
                Some(KILL)
            );
        }
    }
}
