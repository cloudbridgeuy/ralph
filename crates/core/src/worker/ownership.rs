use super::{
    agent_pid_path, branch_name, marker_paths, spawn_record_path, status_path, usage_seen_path,
    HarnessId,
};
use std::path::{Path, PathBuf};

pub const FALLBACK_BASE_BRANCH: &str = "main";
const ORIGIN_PREFIX: &str = "refs/remotes/origin/";

pub fn base_config_key(id: &str) -> String {
    format!("branch.{}.ralphBase", branch_name(id))
}

pub fn legacy_base_unset_warning(id: &str, exit_code: Option<i32>) -> Option<String> {
    match exit_code {
        Some(0) | Some(5) => None,
        _ => Some(format!(
            "Warning: the legacy base record for worker {id} is still in git config. Run: git config --unset {}",
            base_config_key(id)
        )),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Base {
    pub branch: String,
    pub warning: Option<String>,
}

pub fn base_branch(configured: Result<Option<&str>, &str>, origin_head: Option<&str>) -> Base {
    let (configured, config_error) = match configured {
        Ok(configured) => (configured, None),
        Err(error) => (None, Some(error)),
    };
    let origin_default = origin_head.map(|head| {
        head.trim()
            .strip_prefix(ORIGIN_PREFIX)
            .unwrap_or(head.trim())
    });
    let branch = [configured, origin_default]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|branch| !branch.is_empty())
        .unwrap_or(FALLBACK_BASE_BRANCH)
        .to_string();
    let warning = config_error.map(|error| {
        format!(
            "Warning: [chat] worker_base was skipped because the ralph config did not load ({error}). Unmerged commits were checked against {branch} instead."
        )
    });
    Base { branch, warning }
}

pub fn project_slug(repo: &Path) -> String {
    let slug: String = repo
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    if slug.is_empty() {
        "repo".to_string()
    } else {
        slug
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseState {
    pub id: String,
    pub dirty_worktree: Option<bool>,
    pub base: String,
    pub unmerged_commits: Option<usize>,
    pub opencode: bool,
    pub markers: bool,
    pub kind: Option<HarnessId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseStep {
    RemoveOpencodeSession,
    TerminateAgy,
    TerminateCursor,
    TerminateCodex,
    TerminateClaude,
    RemoveWorktree { force: bool, abandon: bool },
    DeleteBranch,
    PruneWorktrees,
    ClearMarkers,
}

pub fn lane_observations(
    lane: bool,
    dirty: Option<bool>,
    unmerged: Option<usize>,
) -> (Option<bool>, Option<usize>) {
    if lane {
        (None, None)
    } else {
        (dirty, unmerged)
    }
}

pub fn close_clear_paths(store: &Path, id: &str) -> Vec<PathBuf> {
    let mut paths = vec![agent_pid_path(store, id)];
    paths.extend(marker_paths(store, id));
    paths.push(status_path(store, id));
    paths.push(usage_seen_path(store, id));
    paths.push(spawn_record_path(store, id));
    paths
}

pub fn stop_step(kind: HarnessId) -> CloseStep {
    match kind {
        HarnessId::Agy => CloseStep::TerminateAgy,
        HarnessId::Cursor => CloseStep::TerminateCursor,
        HarnessId::Opencode => CloseStep::RemoveOpencodeSession,
        HarnessId::Codex => CloseStep::TerminateCodex,
        HarnessId::Claude => CloseStep::TerminateClaude,
    }
}

pub fn in_place_close(kind: Option<HarnessId>) -> Vec<CloseStep> {
    kind.map(stop_step)
        .into_iter()
        .chain([CloseStep::ClearMarkers])
        .collect()
}

pub fn close_plan(state: &CloseState, abandon: bool) -> Result<Vec<CloseStep>, String> {
    let id = &state.id;
    let nothing_left =
        state.kind.is_none() && state.dirty_worktree.is_none() && state.unmerged_commits.is_none();
    if nothing_left && state.markers {
        return Ok(vec![CloseStep::ClearMarkers]);
    }
    if nothing_left {
        return Err(format!(
            "Worker {id} has no process, worktree or branch to close."
        ));
    }
    if !abandon {
        if let Some(count @ 1..) = state.unmerged_commits {
            return Err(format!(
                "Branch {} has {count} commit(s) not in {}. Merge it first, or close with abandon to drop them.",
                branch_name(id),
                state.base
            ));
        }
        if state.dirty_worktree == Some(true) {
            return Err(format!(
                "Worker {id}'s worktree has uncommitted changes. Commit them, or close with abandon to drop them."
            ));
        }
    }
    let mut steps = Vec::new();
    if state.opencode && state.kind != Some(HarnessId::Opencode) {
        steps.push(CloseStep::RemoveOpencodeSession);
    }
    steps.extend(state.kind.map(stop_step));
    if let Some(dirty) = state.dirty_worktree {
        steps.push(CloseStep::RemoveWorktree {
            force: dirty,
            abandon,
        });
    }
    if state.unmerged_commits.is_some() {
        steps.push(CloseStep::DeleteBranch);
    }
    steps.push(CloseStep::PruneWorktrees);
    steps.push(CloseStep::ClearMarkers);
    Ok(steps)
}

pub fn close_summary(id: &str, steps: &[CloseStep]) -> String {
    let done: Vec<String> = steps
        .iter()
        .filter_map(|step| match step {
            CloseStep::TerminateAgy => Some("stopped its agy process".into()),
            CloseStep::TerminateCursor => Some("stopped its cursor process".into()),
            CloseStep::TerminateCodex => Some("stopped its codex process".into()),
            CloseStep::TerminateClaude => Some("stopped its claude process".into()),
            CloseStep::RemoveWorktree { .. } => Some("removed its worktree".into()),
            CloseStep::DeleteBranch => Some(format!("deleted branch {}", branch_name(id))),
            CloseStep::RemoveOpencodeSession
            | CloseStep::PruneWorktrees
            | CloseStep::ClearMarkers => None,
        })
        .collect();
    let done = if done.is_empty() {
        "cleared its markers".to_string()
    } else {
        done.join(", ")
    };
    let note = if steps.contains(&CloseStep::RemoveOpencodeSession) {
        " Evicted its opencode location."
    } else {
        ""
    };
    format!("Closed worker {id}: {done}.{note}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::{close_kind, LiveHarness};

    #[test]
    fn project_slug_keeps_letters_digits_and_dashes() {
        assert_eq!(project_slug(Path::new("/x/ralph")), "ralph");
        assert_eq!(project_slug(Path::new("/x/my repo.v2:")), "myrepov2");
        assert_eq!(project_slug(Path::new("/x/mcp-tools")), "mcp-tools");
        assert_eq!(project_slug(Path::new("/x/...")), "repo");
        assert_eq!(project_slug(Path::new("/")), "repo");
    }

    fn close_state(kind: Option<HarnessId>) -> CloseState {
        CloseState {
            id: "A".into(),
            dirty_worktree: Some(false),
            base: "main".into(),
            unmerged_commits: Some(0),
            opencode: false,
            markers: false,
            kind,
        }
    }

    #[test]
    fn close_plan_runs_every_step_in_order_for_a_merged_opencode_worker() {
        let mut state = close_state(None);
        state.opencode = true;
        assert_eq!(
            close_plan(&state, false),
            Ok(vec![
                CloseStep::RemoveOpencodeSession,
                CloseStep::RemoveWorktree {
                    force: false,
                    abandon: false
                },
                CloseStep::DeleteBranch,
                CloseStep::PruneWorktrees,
                CloseStep::ClearMarkers,
            ])
        );
    }

    #[test]
    fn agy_close_terminates_only_the_agy_worker() {
        let state = close_state(Some(HarnessId::Agy));
        let Ok(steps) = close_plan(&state, false) else {
            panic!("agy close plan failed")
        };
        assert!(steps.contains(&CloseStep::TerminateAgy));
        assert!(!steps.contains(&CloseStep::TerminateCursor));
    }

    #[test]
    fn close_plan_terminates_a_cursor_worker() {
        let state = close_state(Some(HarnessId::Cursor));
        let steps = close_plan(&state, false).unwrap();
        assert_eq!(steps[0], CloseStep::TerminateCursor);
    }

    #[test]
    fn close_plan_terminates_a_codex_worker() {
        let state = close_state(Some(HarnessId::Codex));
        let steps = close_plan(&state, false).unwrap();
        assert_eq!(steps[0], CloseStep::TerminateCodex);
    }

    #[test]
    fn close_plan_terminates_a_claude_worker() {
        let state = close_state(Some(HarnessId::Claude));
        let steps = close_plan(&state, false).unwrap();
        assert_eq!(steps[0], CloseStep::TerminateClaude);
    }

    #[test]
    fn stopping_a_worker_ends_the_process_its_harness_runs_in() {
        for (kind, step) in [
            (HarnessId::Claude, CloseStep::TerminateClaude),
            (HarnessId::Codex, CloseStep::TerminateCodex),
            (HarnessId::Cursor, CloseStep::TerminateCursor),
            (HarnessId::Agy, CloseStep::TerminateAgy),
            (HarnessId::Opencode, CloseStep::RemoveOpencodeSession),
        ] {
            assert_eq!(stop_step(kind), step, "{kind:?}");
        }
    }

    #[test]
    fn closing_a_dead_worker_stops_no_process() {
        let state = close_state(close_kind(LiveHarness::default()));
        let steps = close_plan(&state, false).unwrap();
        assert!(matches!(steps[0], CloseStep::RemoveWorktree { .. }));
    }

    #[test]
    fn close_summary_names_the_worktree_and_branch() {
        let steps = [
            CloseStep::RemoveWorktree {
                force: false,
                abandon: false,
            },
            CloseStep::DeleteBranch,
            CloseStep::PruneWorktrees,
            CloseStep::ClearMarkers,
        ];
        assert_eq!(
            close_summary("A", &steps),
            "Closed worker A: removed its worktree, deleted branch worker/A."
        );
    }

    #[test]
    fn close_summary_names_the_stopped_process() {
        let steps = [
            CloseStep::TerminateClaude,
            CloseStep::RemoveWorktree {
                force: true,
                abandon: false,
            },
            CloseStep::PruneWorktrees,
            CloseStep::ClearMarkers,
        ];
        let summary = close_summary("A", &steps);
        assert_eq!(
            summary,
            "Closed worker A: stopped its claude process, removed its worktree."
        );
    }

    #[test]
    fn closing_a_claude_record_runs_the_headless_shutdown() {
        let state = close_state(Some(serde_json::from_str("\"claude\"").unwrap()));
        let steps = close_plan(&state, false).unwrap();
        assert_eq!(steps[0], CloseStep::TerminateClaude);
    }

    #[test]
    fn opencode_close_ends_only_its_session_without_stopping_the_shared_server() {
        for opencode in [false, true] {
            let mut state = close_state(Some(HarnessId::Opencode));
            state.opencode = opencode;
            assert_eq!(
                close_plan(&state, false),
                Ok(vec![
                    CloseStep::RemoveOpencodeSession,
                    CloseStep::RemoveWorktree {
                        force: false,
                        abandon: false
                    },
                    CloseStep::DeleteBranch,
                    CloseStep::PruneWorktrees,
                    CloseStep::ClearMarkers,
                ])
            );
        }
    }

    #[test]
    fn opencode_close_without_an_owner_removes_the_session_before_the_worktree() {
        let mut state = close_state(Some(HarnessId::Opencode));
        state.opencode = true;
        assert_eq!(
            close_plan(&state, false),
            Ok(vec![
                CloseStep::RemoveOpencodeSession,
                CloseStep::RemoveWorktree {
                    force: false,
                    abandon: false
                },
                CloseStep::DeleteBranch,
                CloseStep::PruneWorktrees,
                CloseStep::ClearMarkers,
            ])
        );
    }

    #[test]
    fn cursor_close_preserves_legacy_opencode_session_cleanup() {
        let mut state = close_state(Some(HarnessId::Cursor));
        state.opencode = true;
        assert_eq!(
            close_plan(&state, false),
            Ok(vec![
                CloseStep::RemoveOpencodeSession,
                CloseStep::TerminateCursor,
                CloseStep::RemoveWorktree {
                    force: false,
                    abandon: false
                },
                CloseStep::DeleteBranch,
                CloseStep::PruneWorktrees,
                CloseStep::ClearMarkers,
            ])
        );
    }

    #[test]
    fn close_plan_skips_what_is_already_gone() {
        let mut state = close_state(None);
        state.dirty_worktree = None;
        assert_eq!(
            close_plan(&state, false),
            Ok(vec![
                CloseStep::DeleteBranch,
                CloseStep::PruneWorktrees,
                CloseStep::ClearMarkers
            ])
        );
        state.unmerged_commits = None;
        assert!(close_plan(&state, true).is_err());
    }

    #[test]
    fn the_nothing_left_refusal_does_not_name_tmux() {
        let mut state = close_state(None);
        (state.dirty_worktree, state.unmerged_commits) = (None, None);
        assert_eq!(
            close_plan(&state, false).unwrap_err(),
            "Worker A has no process, worktree or branch to close."
        );
    }

    #[test]
    fn close_clears_every_marker_the_status_file_and_the_spawn_record() {
        let paths = close_clear_paths(Path::new("/s"), "A");
        assert_eq!(paths.len(), marker_paths(Path::new("/s"), "A").len() + 4);
        assert_eq!(paths.first(), Some(&PathBuf::from("/s/agent-pid/A")));
        assert!(marker_paths(Path::new("/s"), "A")
            .iter()
            .all(|marker| paths.contains(marker)));
        assert!(paths.contains(&PathBuf::from("/s/status/A")));
        assert!(paths.contains(&PathBuf::from("/s/workers/A.usage-seen")));
        assert_eq!(paths.last(), Some(&PathBuf::from("/s/spawn/A")));
    }

    #[test]
    fn retired_auto_continue_record_is_outside_close_cleanup() {
        let paths = close_clear_paths(Path::new("/s"), "A");
        assert!(!paths.contains(&PathBuf::from("/s/auto-continued/A")));
    }

    #[test]
    fn close_plan_clears_markers_when_nothing_else_is_left() {
        let mut state = close_state(None);
        state.dirty_worktree = None;
        state.unmerged_commits = None;
        state.markers = true;
        assert_eq!(close_plan(&state, false), Ok(vec![CloseStep::ClearMarkers]));
    }

    #[test]
    fn close_plan_markers_do_not_bypass_refusals() {
        let mut unmerged = close_state(None);
        unmerged.unmerged_commits = Some(1);
        unmerged.markers = true;
        assert!(close_plan(&unmerged, false).is_err());

        let mut dirty = close_state(None);
        dirty.dirty_worktree = Some(true);
        dirty.markers = true;
        assert!(close_plan(&dirty, false).is_err());
    }

    #[test]
    fn close_plan_refuses_unmerged_or_dirty_work_unless_abandoned() {
        let mut unmerged = close_state(None);
        unmerged.unmerged_commits = Some(2);
        assert!(close_plan(&unmerged, false)
            .unwrap_err()
            .contains("2 commit(s) not in main"));
        assert!(close_plan(&unmerged, true).is_ok());

        let mut dirty = close_state(None);
        dirty.dirty_worktree = Some(true);
        assert!(close_plan(&dirty, false)
            .unwrap_err()
            .contains("uncommitted changes"));
        assert!(close_plan(&dirty, true)
            .unwrap()
            .contains(&CloseStep::RemoveWorktree {
                force: true,
                abandon: true
            }));
    }

    fn branch(configured: Option<&str>, origin_head: Option<&str>) -> String {
        base_branch(Ok(configured), origin_head).branch
    }

    #[test]
    fn base_branch_prefers_config_then_origin_head_then_main() {
        let origin = Some("refs/remotes/origin/trunk\n");
        assert_eq!(branch(Some("dev"), origin), "dev");
        assert_eq!(branch(None, origin), "trunk");
        assert_eq!(branch(Some(" "), origin), "trunk");
        assert_eq!(branch(None, None), "main");
        assert_eq!(branch(None, Some("")), "main");
    }

    #[test]
    fn base_branch_chooses_the_default_branch_when_origin_head_is_present() {
        assert_eq!(
            base_branch(Ok(None), Some("refs/remotes/origin/main")),
            Base {
                branch: "main".into(),
                warning: None
            }
        );
    }

    #[test]
    fn base_branch_uses_a_valid_worker_base_without_warning() {
        assert_eq!(
            base_branch(Ok(Some("develop")), Some("refs/remotes/origin/main")),
            Base {
                branch: "develop".into(),
                warning: None
            }
        );
    }

    #[test]
    fn base_branch_falls_back_to_main_without_origin_head_and_does_not_warn() {
        assert_eq!(
            base_branch(Ok(None), None),
            Base {
                branch: "main".into(),
                warning: None
            }
        );
    }

    #[test]
    fn base_branch_warns_and_falls_back_when_the_config_fails_to_load() {
        let error = "Failed to parse config file at /c/config.toml: expected `=`";
        let base = base_branch(Err(error), Some("refs/remotes/origin/trunk"));
        assert_eq!(base.branch, "trunk");
        let warning = base.warning.unwrap();
        assert!(warning.contains("worker_base was skipped"), "{warning}");
        assert!(warning.contains(error), "{warning}");
        assert!(
            warning.ends_with("checked against trunk instead."),
            "{warning}"
        );
        assert_eq!(base_branch(Err(error), None).branch, "main");
    }

    #[test]
    fn base_config_key_lives_under_the_worker_branch() {
        assert_eq!(base_config_key("GUZ-1"), "branch.worker/GUZ-1.ralphBase");
    }

    #[test]
    fn legacy_base_unset_is_silent_when_removed_or_missing() {
        assert_eq!(legacy_base_unset_warning("GUZ-1", Some(0)), None);
        assert_eq!(legacy_base_unset_warning("GUZ-1", Some(5)), None);
    }

    #[test]
    fn legacy_base_unset_failure_warns_with_the_exact_command() {
        let warning = legacy_base_unset_warning("GUZ-1", Some(1)).unwrap();
        assert!(warning.starts_with("Warning: "), "{warning}");
        assert!(
            warning.contains("git config --unset branch.worker/GUZ-1.ralphBase"),
            "{warning}"
        );
    }

    #[test]
    fn legacy_base_unset_without_an_exit_code_warns() {
        assert!(legacy_base_unset_warning("GUZ-1", None).is_some());
    }

    #[test]
    fn close_plan_names_the_base_branch_in_the_unmerged_refusal() {
        let mut state = close_state(None);
        state.base = "develop".into();
        state.unmerged_commits = Some(1);
        assert!(close_plan(&state, false)
            .unwrap_err()
            .contains("1 commit(s) not in develop"));
    }

    #[test]
    fn close_plan_deletes_the_branch_when_its_commits_are_in_main() {
        let state = close_state(None);
        assert_eq!(state.base, "main");
        assert_eq!(state.unmerged_commits, Some(0));
        assert!(close_plan(&state, false)
            .unwrap()
            .contains(&CloseStep::DeleteBranch));
    }

    #[test]
    fn close_plan_refuses_commits_not_in_main_unless_abandoned() {
        let mut state = close_state(None);
        state.unmerged_commits = Some(3);
        let refusal = close_plan(&state, false).unwrap_err();
        assert!(refusal.contains("3 commit(s) not in main"), "{refusal}");
        assert!(close_plan(&state, true)
            .unwrap()
            .contains(&CloseStep::DeleteBranch));
    }

    #[test]
    fn a_lane_hides_its_worktree_and_branch_from_the_close_plan() {
        assert_eq!(lane_observations(true, Some(true), Some(3)), (None, None));
        assert_eq!(
            lane_observations(false, Some(true), Some(3)),
            (Some(true), Some(3))
        );
        let mut state = close_state(Some(HarnessId::Claude));
        (state.dirty_worktree, state.unmerged_commits) =
            lane_observations(true, Some(true), Some(3));
        let steps = close_plan(&state, false).unwrap();
        assert!(steps.iter().all(|step| !matches!(
            step,
            CloseStep::RemoveWorktree { .. } | CloseStep::DeleteBranch
        )));
    }

    #[test]
    fn close_plan_marks_an_abandoned_removal() {
        let mut state = close_state(None);
        state.dirty_worktree = Some(true);
        assert!(close_plan(&state, true)
            .unwrap()
            .contains(&CloseStep::RemoveWorktree {
                force: true,
                abandon: true
            }));
    }

    #[test]
    fn close_plan_keeps_the_branch_flag_off_without_abandon() {
        let state = close_state(None);
        assert!(close_plan(&state, false)
            .unwrap()
            .contains(&CloseStep::RemoveWorktree {
                force: false,
                abandon: false
            }));
    }

    #[test]
    fn abandon_never_adds_git_steps_in_place() {
        for kind in HarnessId::ALL {
            assert_eq!(
                in_place_close(Some(kind)),
                [stop_step(kind), CloseStep::ClearMarkers]
            );
        }
        assert_eq!(in_place_close(None), [CloseStep::ClearMarkers]);
    }
}
