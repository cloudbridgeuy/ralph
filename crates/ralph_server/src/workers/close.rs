use super::{
    clear_marker, locate_repo, locate_worktree, read_spawn, resolve_base_branch, run, stdout_line,
    unset_legacy_base, Workers,
};
use crate::claude_cleanup::cleanup_worktree_leftovers;
use crate::config::AppConfig;
use crate::cursor_cleanup::cleanup_cursor_leftovers;
use crate::cursor_mcp_auth::sync_cursor_mcp_auth_back;
use crate::cursor_sweep::sweep_worker_server;
use crate::git_probe::branch_exists;
use crate::outcome_log;
use crate::tool_path::tool_command;
use crate::warn::warn_if_err;
use crate::worker_changes::WorkerChanges;
use ralph_core::claude_leftovers::{
    cleans_claude_leftovers, spawned_claude_files, trust_lock_path, CLAUDE_CONFIG_DIR_ENV,
};
use ralph_core::cursor_leftovers::cleans_cursor_leftovers;
use ralph_core::worker::{
    branch_name, close_clear_paths, close_event, close_harness, close_kind, close_plan,
    close_remove_paths, close_summary, diff_range, in_place_close, lane_observations, turn_count,
    CloseFacts, CloseState, CloseStep, HandoffFiles, HarnessId, LiveHarness, SpawnPlacement,
    SpawnRecord, WorktreeDir, OPENCODE_CONFIG_FILE,
};
use ralph_core::workers_view::{parse_numstat, Diff};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

fn branch_diff(repo: &Path, range: &str) -> Option<Diff> {
    let output = run(tool_command("git")
        .arg("-C")
        .arg(repo)
        .args(["diff", "--numstat", "--end-of-options"])
        .arg(range))
    .ok()?;
    Some(parse_numstat(&String::from_utf8_lossy(&output.stdout)))
}

#[derive(Debug)]
pub enum CloseOutcome {
    Closed(String),
    StoppedOnly(String),
}

impl Workers {
    pub(crate) fn may_clean_workspace(store: &Path, id: &str, kind: HarnessId) -> bool {
        matches!(read_spawn(store,id),Ok(Some(record)) if !matches!(record.placement,SpawnPlacement::InPlace{..}) && record.harness.is_none_or(|expected| expected==kind))
    }

    pub(super) fn owned_kind(&self, id: &str) -> io::Result<Option<HarnessId>> {
        let mut found = None;
        for kind in HarnessId::ALL {
            let files = match kind {
                HarnessId::Agy => HandoffFiles::agy,
                HarnessId::Codex => HandoffFiles::codex,
                HarnessId::Claude => HandoffFiles::claude,
                HarnessId::Cursor => HandoffFiles::cursor,
                HarnessId::Opencode => HandoffFiles::opencode,
            }(&self.store_dir, id);
            if !files.owner.try_exists()? {
                if kind == HarnessId::Agy && super::agy::saved_agy(&self.store_dir, &files) {
                    self.check_agy(id, true)?;
                } else if kind == HarnessId::Opencode && files.session.try_exists()? {
                    return Err(io::Error::other("cannot verify opencode ownership"));
                } else {
                    continue;
                }
            } else if !crate::cursor_owner::caller_owns(&files)
                || !crate::cursor_owner::owner_facts(&files.owner)
                    .is_some_and(|(_, facts)| facts.chat_alive)
            {
                return Err(io::Error::other(format!(
                    "worker {id} belongs to another or unreadable chat"
                )));
            }
            if found.replace(kind).is_some() {
                return Err(io::Error::other("ambiguous worker owner"));
            }
        }
        Ok(found)
    }

    pub fn close(&self, id: &str, abandon: bool) -> io::Result<CloseOutcome> {
        let Some(record) = read_spawn(&self.store_dir, id)? else {
            return self.stop_owned(id, None).map(CloseOutcome::StoppedOnly);
        };
        if let SpawnPlacement::InPlace { dir } = &record.placement {
            let kind = self.owned_kind(id)?;
            if kind.is_some() && kind != record.harness {
                return Err(io::Error::other(
                    "worker harness does not match spawn record",
                ));
            }
            for step in in_place_close(kind) {
                if step == CloseStep::ClearMarkers {
                    self.clear_in_place(id, record.harness)?;
                } else {
                    self.local_step(&step, id)?;
                }
            }
            outcome_log::record(&self.store_dir, id, |key| {
                close_event(&CloseFacts {
                    key,
                    abandon,
                    commit_count: None,
                    dirty: None,
                    spawn_at: Some(record.at),
                    diff: None,
                    turns: None,
                })
            });
            return Ok(CloseOutcome::Closed(format!(
                "Closed worker {id} in place. Kept {}.",
                dir.display()
            )));
        }
        self.close_git(id, abandon, record)
            .map(CloseOutcome::Closed)
    }

    fn clear_in_place(&self, id: &str, harness: Option<HarnessId>) -> io::Result<()> {
        let files = match harness {
            Some(HarnessId::Agy) => HandoffFiles::agy,
            Some(HarnessId::Claude) => HandoffFiles::claude,
            Some(HarnessId::Codex) => HandoffFiles::codex,
            _ => return Err(io::Error::other("unknown in-place harness")),
        }(&self.store_dir, id);
        for path in files.all().into_iter().chain([files.session.as_path()]) {
            clear_marker(path)?;
        }
        for path in close_remove_paths(&self.store_dir, id)
            .into_iter()
            .chain(close_clear_paths(&self.store_dir, id))
        {
            clear_marker(&path)?;
        }
        Ok(())
    }

    fn close_git(&self, id: &str, abandon: bool, record: SpawnRecord) -> io::Result<String> {
        let repo = locate_repo(&record)?;
        self.refuse_busy_headless(id, true)?;
        let config = AppConfig::load().map_err(|e| e.to_string());
        let lane = record.lane();
        let (worktree, worktree_dir) = match lane {
            Some(lane) => (
                PathBuf::from(lane),
                WorktreeDir {
                    path: repo.clone(),
                    warning: None,
                },
            ),
            None => locate_worktree(&repo, id, self.worktree_dir.as_deref(), config.as_ref())?,
        };
        let branch = branch_name(id);
        let dirty_worktree = if worktree.join(".git").exists() {
            Some(
                !run(tool_command("git")
                    .arg("-C")
                    .arg(&worktree)
                    .args(["status", "--porcelain"]))?
                .stdout
                .is_empty(),
            )
        } else {
            None
        };
        let base = resolve_base_branch(&repo, &config)?;
        let unmerged_commits = if branch_exists(&repo, &branch)? {
            let count = stdout_line(run(tool_command("git")
                .arg("-C")
                .arg(&repo)
                .args(["rev-list", "--count"])
                .arg(format!("{}..{branch}", base.branch)))?);
            Some(count.parse().map_err(io::Error::other)?)
        } else {
            None
        };
        let (dirty_worktree, unmerged_commits) =
            lane_observations(lane.is_some(), dirty_worktree, unmerged_commits);
        let live = LiveHarness {
            agy: {
                let files = HandoffFiles::agy(&self.store_dir, id);
                files.owner.exists() || super::agy::saved_agy(&self.store_dir, &files)
            },
            cursor: HandoffFiles::cursor(&self.store_dir, id).owner.exists(),
            codex: self.codex_running(id),
            claude: self.claude_running(id),
            opencode: self.opencode_http(id),
        };
        let kind = close_kind(live);
        let logged_kind = close_harness(record.harness, live);
        let opencode =
            kind == Some(HarnessId::Opencode) || worktree.join(OPENCODE_CONFIG_FILE).exists();
        let state = CloseState {
            id: id.to_string(),
            dirty_worktree,
            base: base.branch.clone(),
            unmerged_commits,
            opencode,
            markers: close_clear_paths(&self.store_dir, id)
                .iter()
                .chain(&close_remove_paths(&self.store_dir, id))
                .any(|marker| marker.exists()),
            kind,
        };
        let with_warning = |text: String| {
            [&base.warning, &worktree_dir.warning]
                .into_iter()
                .flatten()
                .fold(text, |text, warning| format!("{text} {warning}"))
        };
        let steps = close_plan(&state, abandon)
            .map_err(|refusal| io::Error::other(with_warning(refusal)))?;
        let spawn_at = Some(record.at);
        let diff = unmerged_commits
            .and(diff_range(record.base_sha.as_deref(), &branch))
            .and_then(|range| branch_diff(&repo, &range));
        let real_worktree = fs::canonicalize(&worktree).unwrap_or_else(|_| worktree.clone());
        let changes = WorkerChanges::open(&self.site(id, &worktree));
        let turns = changes
            .as_ref()
            .and_then(|changes| changes.turns().ok())
            .and_then(|ids| turn_count(logged_kind, &ids));
        let mut notes = Vec::new();
        for step in &steps {
            notes.extend(self.close_step(step, &repo, &worktree, id).map_err(|e| {
                io::Error::other(format!("closing worker {id} stopped at {step:?}: {e}"))
            })?);
        }
        if steps != [CloseStep::ClearMarkers] {
            outcome_log::record(&self.store_dir, id, |key| {
                close_event(&CloseFacts {
                    key,
                    abandon,
                    commit_count: unmerged_commits.and_then(|count| u64::try_from(count).ok()),
                    dirty: dirty_worktree,
                    spawn_at,
                    diff: diff.as_ref(),
                    turns,
                })
            });
        }
        if let Some(changes) = &changes {
            warn_if_err(changes.clear(), "Failed to clear worker snapshots");
        }
        let unset_warning = unset_legacy_base(&repo, id);
        if state.kind != Some(HarnessId::Agy) {
            let files = HandoffFiles::cursor(&self.store_dir, id);
            clear_marker(&files.session)?;
            clear_marker(&files.interrupt_result)?;
            clear_marker(&HandoffFiles::codex(&self.store_dir, id).session)?;
        }
        if steps == [CloseStep::ClearMarkers] {
            return Ok(unset_warning.into_iter().fold(
                with_warning(format!(
                    "Closed worker {id}: only its markers were left; removed them."
                )),
                |text, warning| format!("{text} {warning}"),
            ));
        }
        let leftovers = if cleans_claude_leftovers(&state, &steps) {
            dirs::home_dir()
                .map(|home| {
                    let lock = trust_lock_path(dirs::data_dir().as_deref());
                    let inherited = std::env::var_os(CLAUDE_CONFIG_DIR_ENV).map(PathBuf::from);
                    let files = spawned_claude_files(
                        config
                            .as_ref()
                            .ok()
                            .and_then(|config| config.claude.config_dir.as_deref()),
                        inherited.as_deref(),
                        &home,
                        &worktree,
                    );
                    cleanup_worktree_leftovers(&files, lock.as_deref(), &worktree)
                })
                .unwrap_or_default()
        } else if cleans_cursor_leftovers(&state, &steps) {
            let porcelain = run(tool_command("git").arg("-C").arg(&repo).args([
                "worktree",
                "list",
                "--porcelain",
            ]))
            .ok()
            .map(|listing| String::from_utf8_lossy(&listing.stdout).into_owned());
            dirs::home_dir()
                .map(|home| {
                    sweep_worker_server(&home.join(".cursor/projects"), &real_worktree);
                    warn_if_err(
                        sync_cursor_mcp_auth_back(&home, &real_worktree, Some(&repo)),
                        "syncing Cursor MCP auth",
                    );
                    cleanup_cursor_leftovers(&home, &worktree, &real_worktree, porcelain.as_deref())
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        Ok(notes
            .into_iter()
            .chain(unset_warning)
            .chain(leftovers)
            .fold(with_warning(close_summary(id, &steps)), |text, warning| {
                format!("{text} {warning}")
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_or_unreadable_record_never_authorizes_workspace_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let path = ralph_core::worker::spawn_record_path(dir.path(), "A");
        for kind in [HarnessId::Cursor, HarnessId::Opencode] {
            assert!(!Workers::may_clean_workspace(dir.path(), "A", kind));
        }
        for raw in ["broken", r#"{"placement":"in_place","dir":"/tmp"}"#] {
            crate::cursor_owner::write_file(&path, raw).unwrap();
            assert!(!Workers::may_clean_workspace(
                dir.path(),
                "A",
                HarnessId::Cursor
            ));
            assert!(!Workers::may_clean_workspace(
                dir.path(),
                "A",
                HarnessId::Opencode
            ));
        }
        fs::write(&path, r#"{"harness":"cursor"}"#).unwrap();
        assert!(Workers::may_clean_workspace(
            dir.path(),
            "A",
            HarnessId::Cursor
        ));
        assert!(!Workers::may_clean_workspace(
            dir.path(),
            "A",
            HarnessId::Opencode
        ));
    }
}
