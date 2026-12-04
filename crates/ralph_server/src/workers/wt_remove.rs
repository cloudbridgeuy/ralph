use std::io;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

fn remove_worktree_with(
    _wt: Command,
    _repo: &Path,
    _worktree: &Path,
    _force: bool,
    _limit: Duration,
) -> io::Result<Option<String>> {
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::super::tests::workers_in;
    use super::*;
    use ralph_core::worker::{CloseStep, WT_REMOVE_LIMIT};
    use std::path::PathBuf;
    use std::time::Instant;
    use tempfile::TempDir;

    struct Fixture {
        _dir: TempDir,
        root: PathBuf,
        repo: PathBuf,
        worktree: PathBuf,
    }

    fn git(repo: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let repo = root.join("repo");
        let worktree = root.join("lane");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        let path = worktree.to_str().unwrap();
        git(&repo, &["worktree", "add", "-q", "-b", "side", path]);
        Fixture {
            _dir: dir,
            root,
            repo,
            worktree,
        }
    }

    fn fake_wt(script: &str, fixture: &Fixture) -> Command {
        let mut command = Command::new("sh");
        command
            .args(["-c", script, "sh"])
            .arg(&fixture.repo)
            .arg(&fixture.worktree);
        command
    }

    fn remove(wt: Command, fixture: &Fixture, limit: Duration) -> io::Result<Option<String>> {
        remove_worktree_with(wt, &fixture.repo, &fixture.worktree, false, limit)
    }

    fn fallback_note(wt: Command, fixture: &Fixture, limit: Duration) -> String {
        let note = remove(wt, fixture, limit).unwrap().unwrap_or_default();
        assert!(!fixture.worktree.exists(), "{note}");
        note
    }

    #[test]
    fn a_wt_that_removes_the_worktree_needs_no_fallback() {
        let fixture = fixture();
        let wt = fake_wt(r#"git -C "$1" worktree remove "$2""#, &fixture);
        assert_eq!(remove(wt, &fixture, WT_REMOVE_LIMIT).unwrap(), None);
        assert!(!fixture.worktree.exists());
    }

    #[test]
    fn a_failing_wt_falls_back_to_git_and_reports_it() {
        let fixture = fixture();
        let note = fallback_note(fake_wt("exit 3", &fixture), &fixture, WT_REMOVE_LIMIT);
        assert!(note.contains("hooks may not have run"), "{note}");
    }

    #[test]
    fn a_hung_wt_is_stopped_at_the_limit_and_falls_back() {
        let fixture = fixture();
        let started = Instant::now();
        let wt = fake_wt("sleep 30", &fixture);
        let note = fallback_note(wt, &fixture, Duration::from_millis(200));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(note.contains("did not finish"), "{note}");
    }

    #[test]
    fn a_missing_wt_falls_back() {
        let fixture = fixture();
        let wt = Command::new(fixture.root.join("no-wt"));
        let note = fallback_note(wt, &fixture, WT_REMOVE_LIMIT);
        assert!(note.contains("could not start"), "{note}");
    }

    #[test]
    fn a_wt_that_exits_zero_but_keeps_the_worktree_falls_back() {
        let fixture = fixture();
        let note = fallback_note(fake_wt("true", &fixture), &fixture, WT_REMOVE_LIMIT);
        let left = format!("left {} in place", fixture.worktree.display());
        assert!(note.contains(&left), "{note}");
    }

    #[test]
    fn git_fallback_failure_returns_both_errors() {
        let mut fixture = fixture();
        fixture.worktree = fixture.root.join("not-a-worktree");
        let wt = fake_wt("exit 1", &fixture);
        let error = remove(wt, &fixture, WT_REMOVE_LIMIT)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        assert!(error.contains("wt remove exited with an error"), "{error}");
        assert!(
            error.contains("git worktree remove also failed:"),
            "{error}"
        );
        assert!(error.contains("not-a-worktree"), "{error}");
    }

    #[test]
    fn delete_branch_step_is_done_when_the_branch_is_already_gone() {
        let fixture = fixture();
        let workers = workers_in(&fixture.root);
        let result = workers.close_step(
            &CloseStep::DeleteBranch,
            &fixture.repo,
            &fixture.worktree,
            "A",
        );
        assert!(result.is_ok(), "{:?}", result.err());
    }
}
