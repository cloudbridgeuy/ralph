use super::{
    agent_pid_path, branch_name, marker_paths, spawn_record_path, status_path, usage_seen_path,
    HarnessId,
};
use crate::worker_stall::auto_continued_path;
use std::path::{Component, Path, PathBuf};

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

pub fn session_name(project: &str, id: &str) -> String {
    format!("ralph-{project}-{id}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggedSession {
    pub name: String,
    pub store: String,
    pub id: String,
}

pub fn tagged_sessions(listing: &str) -> Vec<TaggedSession> {
    listing
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t').map(str::trim);
            let name = fields.next().filter(|name| !name.is_empty())?;
            Some(TaggedSession {
                name: name.to_string(),
                store: fields.next().unwrap_or_default().to_string(),
                id: fields.next().unwrap_or_default().to_string(),
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    Missing,
    Mine(TaggedSession),
    Foreign(TaggedSession),
}

fn normalized(path: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(component);
                }
            }
            other => out.push(other),
        }
    }
    out
}

pub fn same_store(tag: &str, store: &str) -> bool {
    !tag.trim().is_empty()
        && !store.trim().is_empty()
        && normalized(tag.trim()) == normalized(store.trim())
}

pub fn session_owner(sessions: &[TaggedSession], store: &str, project: &str, id: &str) -> Owner {
    let names = [session_name(project, id), format!("ralph-{id}")];
    let found: Vec<&TaggedSession> = sessions
        .iter()
        .filter(|session| {
            names.contains(&session.name) || (session.id == id && same_store(&session.store, store))
        })
        .collect();
    match found
        .iter()
        .find(|session| !same_store(&session.store, store))
    {
        Some(foreign) => Owner::Foreign((*foreign).clone()),
        None => found
            .first()
            .map_or(Owner::Missing, |mine| Owner::Mine((*mine).clone())),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseState {
    pub id: String,
    pub owner: Owner,
    pub dirty_worktree: Option<bool>,
    pub base: String,
    pub unmerged_commits: Option<usize>,
    pub opencode: bool,
    pub markers: bool,
    pub kind: HarnessId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseStep {
    RemoveOpencodeSession,
    KillSession(String),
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
    paths.push(auto_continued_path(store, id));
    paths.push(spawn_record_path(store, id));
    paths
}

pub fn session_survived_kill(kill_ok: bool, listed: Option<bool>) -> bool {
    listed.unwrap_or(!kill_ok)
}

pub fn stop_step(kind: HarnessId, owner: &Owner) -> Option<CloseStep> {
    match kind {
        HarnessId::Agy => Some(CloseStep::TerminateAgy),
        HarnessId::Cursor => Some(CloseStep::TerminateCursor),
        HarnessId::Opencode => Some(CloseStep::RemoveOpencodeSession),
        HarnessId::Codex => Some(CloseStep::TerminateCodex),
        HarnessId::Claude => Some(CloseStep::TerminateClaude),
        HarnessId::ClaudeTmux => match owner {
            Owner::Mine(session) | Owner::Foreign(session) => {
                Some(CloseStep::KillSession(session.name.clone()))
            }
            Owner::Missing => None,
        },
    }
}

pub fn close_plan(
    state: &CloseState,
    abandon: bool,
    force: bool,
) -> Result<Vec<CloseStep>, String> {
    let id = &state.id;
    if let (Owner::Foreign(session), false) = (&state.owner, force) {
        return Err(format!(
            "Worker {id} belongs to another chat (store {}). Not closing it.",
            session.store
        ));
    }
    let nothing_left = state.owner == Owner::Missing
        && state.dirty_worktree.is_none()
        && state.unmerged_commits.is_none();
    if nothing_left && state.markers {
        return Ok(vec![CloseStep::ClearMarkers]);
    }
    if nothing_left {
        return Err(format!(
            "Worker {id} has no tmux session, worktree or branch to close."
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
    if state.opencode && state.kind != HarnessId::Opencode {
        steps.push(CloseStep::RemoveOpencodeSession);
    }
    steps.extend(stop_step(state.kind, &state.owner));
    if let Some(dirty) = state.dirty_worktree {
        steps.push(CloseStep::RemoveWorktree {
            force: dirty,
            abandon: false,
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
            CloseStep::KillSession(session) => Some(format!("killed tmux session {session}")),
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

    #[test]
    fn session_names_differ_per_project_for_the_same_id() {
        assert_eq!(session_name("ralph", "GUZ-1"), "ralph-ralph-GUZ-1");
        assert_ne!(
            session_name("ralph", "GUZ-1"),
            session_name("mcptools", "GUZ-1")
        );
    }

    fn tagged(name: &str, store: &str) -> TaggedSession {
        TaggedSession {
            name: name.into(),
            store: store.into(),
            id: "A".into(),
        }
    }

    #[test]
    fn tagged_sessions_read_name_store_and_id() {
        let sessions = tagged_sessions("ralph-p-A\t/s\tA\nmain\n\n");
        assert_eq!(
            sessions,
            vec![
                TaggedSession {
                    name: "ralph-p-A".into(),
                    store: "/s".into(),
                    id: "A".into()
                },
                TaggedSession {
                    name: "main".into(),
                    store: "".into(),
                    id: "".into()
                }
            ]
        );
    }

    #[test]
    fn session_owner_compares_the_store_tag() {
        let mine = tagged("ralph-p-A", "/s");
        assert_eq!(
            session_owner(std::slice::from_ref(&mine), "/s", "p", "A"),
            Owner::Mine(mine)
        );
        assert_eq!(
            session_owner(&[tagged("ralph-p-A", "/other")], "/s", "p", "A"),
            Owner::Foreign(tagged("ralph-p-A", "/other"))
        );
        assert_eq!(
            session_owner(&[tagged("ralph-A", "/other")], "/s", "p", "A"),
            Owner::Foreign(tagged("ralph-A", "/other"))
        );
        assert_eq!(
            session_owner(&[tagged("ralph-q-A", "/other")], "/s", "p", "A"),
            Owner::Missing
        );
        assert_eq!(
            session_owner(&[tagged("ralph-p-A", "")], "/s", "p", "A"),
            Owner::Foreign(tagged("ralph-p-A", ""))
        );
    }

    #[test]
    fn session_owner_finds_a_session_tagged_with_this_store_and_id_under_another_name() {
        let mine = tagged("ralph-q-A", "/s");
        assert_eq!(
            session_owner(std::slice::from_ref(&mine), "/s", "p", "A"),
            Owner::Mine(mine)
        );
    }

    #[test]
    fn session_owner_ignores_a_same_id_tag_from_another_store() {
        assert_eq!(
            session_owner(&[tagged("ralph-q-A", "/other")], "/s", "p", "A"),
            Owner::Missing
        );
        assert_eq!(
            session_owner(&[tagged("ralph-q-B", "/s")], "/s", "p", "B"),
            Owner::Missing
        );
    }

    fn close_state(owner: Owner) -> CloseState {
        CloseState {
            id: "A".into(),
            owner,
            dirty_worktree: Some(false),
            base: "main".into(),
            unmerged_commits: Some(0),
            opencode: false,
            markers: false,
            kind: HarnessId::ClaudeTmux,
        }
    }

    #[test]
    fn session_survival_trusts_the_listing_else_the_kill_result() {
        assert!(session_survived_kill(true, Some(true)));
        assert!(!session_survived_kill(false, Some(false)));
        assert!(session_survived_kill(false, None));
        assert!(!session_survived_kill(true, None));
    }

    #[test]
    fn close_plan_runs_every_step_in_order_for_a_merged_opencode_worker() {
        let mut state = close_state(Owner::Mine(tagged("ralph-p-A", "/s")));
        state.opencode = true;
        assert_eq!(
            close_plan(&state, false, false),
            Ok(vec![
                CloseStep::RemoveOpencodeSession,
                CloseStep::KillSession("ralph-p-A".into()),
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
        let mut state = close_state(Owner::Mine(tagged("ralph-p-A", "/s")));
        state.kind = HarnessId::Agy;
        let Ok(steps) = close_plan(&state, false, false) else {
            panic!("agy close plan failed")
        };
        assert!(steps.contains(&CloseStep::TerminateAgy));
        assert!(!steps.contains(&CloseStep::TerminateCursor));
    }

    #[test]
    fn close_plan_terminates_a_cursor_worker_instead_of_killing_a_session() {
        let mut state = close_state(Owner::Mine(tagged("ralph-p-A", "/s")));
        state.kind = HarnessId::Cursor;
        let steps = close_plan(&state, false, false).unwrap();
        assert_eq!(steps[0], CloseStep::TerminateCursor);
        assert!(!steps.iter().any(|s| matches!(s, CloseStep::KillSession(_))));
    }

    #[test]
    fn close_plan_terminates_a_codex_worker_instead_of_killing_a_session() {
        let mut state = close_state(Owner::Mine(tagged("ralph-p-A", "/s")));
        state.kind = HarnessId::Codex;
        let steps = close_plan(&state, false, false).unwrap();
        assert_eq!(steps[0], CloseStep::TerminateCodex);
        assert!(!steps.iter().any(|s| matches!(s, CloseStep::KillSession(_))));
    }

    #[test]
    fn close_plan_terminates_a_claude_worker_instead_of_killing_a_session() {
        let mut state = close_state(Owner::Mine(tagged("ralph-p-A", "/s")));
        state.kind = HarnessId::Claude;
        let steps = close_plan(&state, false, false).unwrap();
        assert_eq!(steps[0], CloseStep::TerminateClaude);
        assert!(!steps.iter().any(|s| matches!(s, CloseStep::KillSession(_))));
    }

    #[test]
    fn stopping_a_worker_ends_the_process_its_harness_runs_in() {
        let owner = Owner::Mine(tagged("ralph-p-A", "/s"));
        for (kind, step) in [
            (HarnessId::Claude, CloseStep::TerminateClaude),
            (HarnessId::Codex, CloseStep::TerminateCodex),
            (HarnessId::Cursor, CloseStep::TerminateCursor),
            (HarnessId::Agy, CloseStep::TerminateAgy),
            (HarnessId::Opencode, CloseStep::RemoveOpencodeSession),
            (
                HarnessId::ClaudeTmux,
                CloseStep::KillSession("ralph-p-A".into()),
            ),
        ] {
            assert_eq!(stop_step(kind, &owner), Some(step), "{kind:?}");
        }
        assert_eq!(stop_step(HarnessId::ClaudeTmux, &Owner::Missing), None);
    }

    #[test]
    fn close_plan_kills_the_tmux_session_of_a_dead_claude_tmux_worker() {
        let mut state = close_state(Owner::Mine(tagged("ralph-ralph-GUZ-1389", "/s")));
        state.kind = close_kind(LiveHarness::default());
        let steps = close_plan(&state, false, false).unwrap();
        assert!(steps.contains(&CloseStep::KillSession("ralph-ralph-GUZ-1389".into())));
        assert!(!steps.contains(&CloseStep::TerminateClaude));
    }

    #[test]
    fn close_summary_names_the_killed_session() {
        let steps = [
            CloseStep::KillSession("ralph-p-A".into()),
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
            "Closed worker A: killed tmux session ralph-p-A, removed its worktree, deleted branch worker/A."
        );
    }

    #[test]
    fn close_summary_omits_sessions_when_no_kill_step_ran() {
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
        assert!(!summary.contains("session"));
    }

    #[test]
    fn closing_a_claude_record_runs_the_headless_shutdown_not_the_tmux_kill() {
        let mut state = close_state(Owner::Mine(tagged("ralph-p-A", "/s")));
        state.kind = serde_json::from_str("\"claude\"").unwrap();
        let steps = close_plan(&state, false, false).unwrap();
        assert_eq!(steps[0], CloseStep::TerminateClaude);
        assert!(!steps.iter().any(|s| matches!(s, CloseStep::KillSession(_))));
    }

    #[test]
    fn opencode_close_ends_only_its_session_without_stopping_the_shared_server() {
        for opencode in [false, true] {
            let mut state = close_state(Owner::Mine(tagged("ralph-p-A", "/s")));
            state.kind = HarnessId::Opencode;
            state.opencode = opencode;
            // The complete plan permits only session removal, never host shutdown,
            // Cursor child termination, or killing a tmux session.
            assert_eq!(
                close_plan(&state, false, false),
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
        let mut state = close_state(Owner::Missing);
        state.kind = HarnessId::Opencode;
        state.opencode = true;
        assert_eq!(
            close_plan(&state, false, false),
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
        let mut state = close_state(Owner::Mine(tagged("ralph-p-A", "/s")));
        state.kind = HarnessId::Cursor;
        state.opencode = true;
        assert_eq!(
            close_plan(&state, false, false),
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
        let mut state = close_state(Owner::Missing);
        state.dirty_worktree = None;
        assert_eq!(
            close_plan(&state, false, false),
            Ok(vec![
                CloseStep::DeleteBranch,
                CloseStep::PruneWorktrees,
                CloseStep::ClearMarkers
            ])
        );
        state.unmerged_commits = None;
        assert!(close_plan(&state, true, false).is_err());
    }

    #[test]
    fn close_clears_every_marker_the_status_file_and_the_spawn_record() {
        let paths = close_clear_paths(Path::new("/s"), "A");
        assert_eq!(paths.len(), marker_paths(Path::new("/s"), "A").len() + 5);
        assert_eq!(paths.first(), Some(&PathBuf::from("/s/agent-pid/A")));
        assert!(paths.contains(&PathBuf::from("/s/auto-continued/A")));
        assert!(marker_paths(Path::new("/s"), "A")
            .iter()
            .all(|marker| paths.contains(marker)));
        assert!(paths.contains(&PathBuf::from("/s/status/A")));
        assert!(paths.contains(&PathBuf::from("/s/workers/A.usage-seen")));
        assert_eq!(paths.last(), Some(&PathBuf::from("/s/spawn/A")));
    }

    #[test]
    fn close_plan_clears_markers_when_nothing_else_is_left() {
        let mut state = close_state(Owner::Missing);
        state.dirty_worktree = None;
        state.unmerged_commits = None;
        state.markers = true;
        assert_eq!(
            close_plan(&state, false, false),
            Ok(vec![CloseStep::ClearMarkers])
        );
    }

    #[test]
    fn close_plan_markers_do_not_bypass_refusals() {
        let mut foreign = close_state(Owner::Foreign(tagged("ralph-p-A", "/other")));
        foreign.markers = true;
        assert!(close_plan(&foreign, true, false).is_err());

        let mut unmerged = close_state(Owner::Missing);
        unmerged.unmerged_commits = Some(1);
        unmerged.markers = true;
        assert!(close_plan(&unmerged, false, false).is_err());

        let mut dirty = close_state(Owner::Missing);
        dirty.dirty_worktree = Some(true);
        dirty.markers = true;
        assert!(close_plan(&dirty, false, false).is_err());
    }

    #[test]
    fn close_plan_refuses_foreign_workers_even_with_abandon() {
        let state = close_state(Owner::Foreign(tagged("ralph-p-A", "/other")));
        let refusal = close_plan(&state, true, false).unwrap_err();
        assert!(refusal.contains("another chat"), "{refusal}");
    }

    #[test]
    fn close_plan_with_force_kills_the_foreign_session_but_keeps_other_refusals() {
        let mut state = close_state(Owner::Foreign(tagged("ralph-p-A", "/other")));
        assert_eq!(
            close_plan(&state, false, true).unwrap(),
            vec![
                CloseStep::KillSession("ralph-p-A".into()),
                CloseStep::RemoveWorktree {
                    force: false,
                    abandon: false
                },
                CloseStep::DeleteBranch,
                CloseStep::PruneWorktrees,
                CloseStep::ClearMarkers,
            ]
        );
        state.unmerged_commits = Some(1);
        assert!(close_plan(&state, false, true).is_err());
        assert!(close_plan(&state, true, true).is_ok());
        state.unmerged_commits = Some(0);
        state.dirty_worktree = Some(true);
        assert!(close_plan(&state, false, true).is_err());
    }

    #[test]
    fn same_store_ignores_lexical_differences() {
        assert!(same_store("/x/chat", "/x/chat"));
        assert!(same_store("/x/chat/", "/x/chat"));
        assert!(same_store("/x//chat", "/x/chat"));
        assert!(same_store("/x/./chat", "/x/chat"));
        assert!(same_store("/x/a/../chat", "/x/chat"));
        assert!(!same_store("/x/chat", "/x/other"));
        assert!(!same_store("", "/x/chat"));
        assert!(!same_store("/x/chat", " "));
        assert!(!same_store("", ""));
    }

    #[test]
    fn close_plan_refuses_unmerged_or_dirty_work_unless_abandoned() {
        let mut unmerged = close_state(Owner::Missing);
        unmerged.unmerged_commits = Some(2);
        assert!(close_plan(&unmerged, false, false)
            .unwrap_err()
            .contains("2 commit(s) not in main"));
        assert!(close_plan(&unmerged, true, false).is_ok());

        let mut dirty = close_state(Owner::Missing);
        dirty.dirty_worktree = Some(true);
        assert!(close_plan(&dirty, false, false)
            .unwrap_err()
            .contains("uncommitted changes"));
        assert!(close_plan(&dirty, true, false)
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
        let mut state = close_state(Owner::Missing);
        state.base = "develop".into();
        state.unmerged_commits = Some(1);
        assert!(close_plan(&state, false, false)
            .unwrap_err()
            .contains("1 commit(s) not in develop"));
    }

    #[test]
    fn close_plan_deletes_the_branch_when_its_commits_are_in_main() {
        let state = close_state(Owner::Missing);
        assert_eq!(state.base, "main");
        assert_eq!(state.unmerged_commits, Some(0));
        assert!(close_plan(&state, false, false)
            .unwrap()
            .contains(&CloseStep::DeleteBranch));
    }

    #[test]
    fn close_plan_refuses_commits_not_in_main_unless_abandoned() {
        let mut state = close_state(Owner::Missing);
        state.unmerged_commits = Some(3);
        let refusal = close_plan(&state, false, false).unwrap_err();
        assert!(refusal.contains("3 commit(s) not in main"), "{refusal}");
        assert!(close_plan(&state, true, false)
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
        let mut state = close_state(Owner::Mine(TaggedSession {
            name: "p-A".into(),
            store: "/s".into(),
            id: "A".into(),
        }));
        (state.dirty_worktree, state.unmerged_commits) =
            lane_observations(true, Some(true), Some(3));
        let steps = close_plan(&state, false, false).unwrap();
        assert!(steps.iter().all(|step| !matches!(
            step,
            CloseStep::RemoveWorktree { .. } | CloseStep::DeleteBranch
        )));
    }

    #[test]
    fn close_plan_marks_an_abandoned_removal() {
        let mut state = close_state(Owner::Missing);
        state.dirty_worktree = Some(true);
        assert!(close_plan(&state, true, false)
            .unwrap()
            .contains(&CloseStep::RemoveWorktree {
                force: true,
                abandon: true
            }));
    }

    #[test]
    fn close_plan_keeps_the_branch_flag_off_without_abandon() {
        let state = close_state(Owner::Missing);
        assert!(close_plan(&state, false, false)
            .unwrap()
            .contains(&CloseStep::RemoveWorktree {
                force: false,
                abandon: false
            }));
    }
}
