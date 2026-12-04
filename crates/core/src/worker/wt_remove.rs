use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

pub const WT_REMOVE_LIMIT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WtRemoval {
    Removed,
    NotStarted(String),
    Failed,
    TimedOut,
}

pub fn wt_remove_args(repo: &Path, worktree: &Path, force: bool, abandon: bool) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["-C".into(), repo.into()];
    args.extend(["remove", "--foreground", "--yes"].map(OsString::from));
    if force {
        args.push("--force".into());
    }
    if abandon {
        args.push("-D".into());
    }
    args.push(worktree.into());
    args
}

pub fn wt_fallback_reason(
    outcome: &WtRemoval,
    still_there: bool,
    worktree: &Path,
) -> Option<String> {
    match outcome {
        WtRemoval::Removed => {
            still_there.then(|| format!("wt remove left {} in place", worktree.display()))
        }
        WtRemoval::NotStarted(error) => Some(format!("wt remove could not start: {error}")),
        WtRemoval::Failed => Some("wt remove exited with an error".to_string()),
        WtRemoval::TimedOut => Some(format!(
            "wt remove did not finish in {} s and was stopped",
            WT_REMOVE_LIMIT.as_secs()
        )),
    }
}

pub fn wt_fallback_note(reason: &str) -> String {
    format!("{reason}; removed the worktree with git worktree remove instead, so worktrunk remove hooks may not have run.")
}

pub fn wt_and_git_failed(reason: &str, git_error: &str) -> String {
    format!("{reason}; git worktree remove also failed: {git_error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(force: bool, abandon: bool) -> Vec<OsString> {
        wt_remove_args(Path::new("/r"), Path::new("/r/w"), force, abandon)
    }

    fn reason(outcome: WtRemoval, still_there: bool) -> Option<String> {
        wt_fallback_reason(&outcome, still_there, Path::new("/r/w"))
    }

    #[test]
    fn wt_remove_args_run_in_the_foreground_without_prompts() {
        assert_eq!(
            args(false, false),
            ["-C", "/r", "remove", "--foreground", "--yes", "/r/w"]
        );
    }

    #[test]
    fn wt_remove_args_force_a_dirty_worktree() {
        let args = args(true, false);
        assert!(args.contains(&OsString::from("--force")), "{args:?}");
        assert!(!args.contains(&OsString::from("-D")), "{args:?}");
    }

    #[test]
    fn wt_remove_args_force_delete_an_abandoned_branch() {
        let args = args(false, true);
        assert!(args.contains(&OsString::from("-D")), "{args:?}");
    }

    #[test]
    fn a_removed_worktree_needs_no_fallback() {
        assert_eq!(reason(WtRemoval::Removed, false), None);
    }

    #[test]
    fn a_worktree_left_after_wt_success_falls_back() {
        assert_eq!(
            reason(WtRemoval::Removed, true).as_deref(),
            Some("wt remove left /r/w in place")
        );
    }

    #[test]
    fn a_failed_wt_falls_back() {
        assert_eq!(
            reason(WtRemoval::Failed, true).as_deref(),
            Some("wt remove exited with an error")
        );
    }

    #[test]
    fn a_timed_out_wt_falls_back_and_names_the_limit() {
        let reason = reason(WtRemoval::TimedOut, true).unwrap_or_default();
        assert!(reason.contains("30 s"), "{reason}");
    }

    #[test]
    fn a_wt_that_could_not_start_falls_back_with_the_spawn_error() {
        let reason = reason(WtRemoval::NotStarted("No such file".into()), true).unwrap_or_default();
        assert!(reason.contains("No such file"), "{reason}");
    }

    #[test]
    fn the_fallback_note_says_hooks_may_not_have_run() {
        assert_eq!(
            wt_fallback_note("wt remove exited with an error"),
            "wt remove exited with an error; removed the worktree with git worktree remove instead, so worktrunk remove hooks may not have run."
        );
    }

    #[test]
    fn a_double_failure_names_both_errors() {
        assert_eq!(
            wt_and_git_failed("wt remove exited with an error", "fatal: nope"),
            "wt remove exited with an error; git worktree remove also failed: fatal: nope"
        );
    }
}
