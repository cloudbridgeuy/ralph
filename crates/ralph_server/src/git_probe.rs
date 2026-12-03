use ralph_core::tool_path::tool_command;
use ralph_core::worker::branch_is_open;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

pub fn branch_exists(repo: &Path, branch: &str) -> io::Result<bool> {
    branch_exists_with(probe_command, repo, branch)
}

fn branch_exists_with(
    make: impl Fn(&Path, &[&str]) -> Command,
    repo: &Path,
    branch: &str,
) -> io::Result<bool> {
    let ref_name = format!("refs/heads/{branch}");
    Ok(make(repo, &["rev-parse", "--verify", "--quiet", &ref_name])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()?
        .success())
}

fn probe_command(repo: &Path, args: &[&str]) -> Command {
    let mut command = tool_command("git");
    command.arg("-C").arg(repo).args(args);
    command
}

pub fn branch_open(repo: &Path, branch: &str) -> bool {
    branch_open_with(probe_command, repo, branch)
}

fn porcelain(success: bool, stdout: &[u8], stderr: &[u8]) -> Result<String, String> {
    if success {
        Ok(String::from_utf8_lossy(stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(stderr).trim().to_string())
    }
}

fn branch_open_with(make: impl Fn(&Path, &[&str]) -> Command, repo: &Path, branch: &str) -> bool {
    let probe = branch_exists_with(&make, repo, branch);
    let listing = make(repo, &["worktree", "list", "--porcelain"]).output();
    match (probe, listing) {
        (Ok(probe), Ok(listing)) => {
            match porcelain(listing.status.success(), &listing.stdout, &listing.stderr) {
                Ok(text) => branch_is_open(probe, &text, branch),
                Err(stderr) => {
                    crate::warn::warn(format!("listing worktrees for {branch}: {stderr}"));
                    false
                }
            }
        }
        (Err(error), _) | (_, Err(error)) => {
            crate::warn::warn(format!("checking branch {branch}: {error}"));
            false
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    const SCRUBBED: [&str; 6] = [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_PREFIX",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
    ];

    pub(crate) fn scrubbed_probe(repo: &Path, args: &[&str]) -> Command {
        let mut command = probe_command(repo, args);
        for key in SCRUBBED {
            command.env_remove(key);
        }
        command
    }

    pub(crate) fn branch_open_scrubbed(repo: &Path, branch: &str) -> bool {
        branch_open_with(scrubbed_probe, repo, branch)
    }

    pub(crate) fn git(dir: &Path, args: &[&str]) {
        let status = scrubbed_probe(dir, &["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;

    #[test]
    fn the_probe_command_removes_no_git_env_var() {
        let command = probe_command(Path::new("."), &["status"]);
        let removed: Vec<_> = command
            .get_envs()
            .filter(|(key, value)| value.is_none() && key.to_string_lossy().starts_with("GIT_"))
            .collect();
        assert!(removed.is_empty(), "{removed:?}");
    }

    #[test]
    fn a_branch_with_a_worktree_is_open() {
        let repo = tempfile::tempdir().unwrap();
        git(repo.path(), &["init", "-q"]);
        git(repo.path(), &["commit", "-q", "--allow-empty", "-m", "x"]);
        let other = tempfile::tempdir().unwrap();
        let path = other.path().join("wt");
        git(
            repo.path(),
            &[
                "worktree",
                "add",
                "-q",
                path.to_str().unwrap(),
                "-b",
                "worker/sched-y",
            ],
        );
        assert!(branch_open_scrubbed(repo.path(), "worker/sched-y"));
    }

    #[test]
    fn a_successful_listing_is_its_stdout() {
        assert_eq!(
            porcelain(true, b"worktree /p\n", b"ignored"),
            Ok("worktree /p\n".to_string())
        );
    }

    #[test]
    fn a_failed_listing_is_its_trimmed_stderr() {
        assert_eq!(
            porcelain(false, b"worktree /p\n", b" fatal: bad\n"),
            Err("fatal: bad".to_string())
        );
    }

    #[test]
    fn a_listing_that_exits_non_zero_leaves_the_branch_not_open() {
        let make = |_: &Path, args: &[&str]| {
            let mut command = Command::new("sh");
            let script = if args[0] == "rev-parse" {
                "exit 1"
            } else {
                "echo 'worktree /p'; echo 'branch refs/heads/worker/sched-z'; echo oops >&2; exit 1"
            };
            command.args(["-c", script]);
            command
        };
        assert!(!branch_open_with(make, Path::new("."), "worker/sched-z"));
    }
}
