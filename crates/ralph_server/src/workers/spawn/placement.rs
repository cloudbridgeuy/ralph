use super::*;
use std::path::PathBuf;

pub(super) struct Prepared {
    pub(super) worktree: PathBuf,
    pub(super) site: Option<WorkerSite>,
    pub(super) base_sha: Option<String>,
    pub(super) started: String,
    pub(super) git: Option<GitSetup>,
}

pub(super) struct GitSetup {
    repo: PathBuf,
    branch: String,
    pub(super) created_worktree: bool,
    pub(super) created_branch: bool,
}

impl Workers {
    pub(super) fn prepare(
        &self,
        args: &SpawnArgs,
        target: &SpawnTarget,
        config: &Result<AppConfig, String>,
        [model_warning, version_warning]: [Option<&str>; 2],
    ) -> io::Result<Prepared> {
        let SpawnArgs {
            id,
            harness,
            scheduled,
            ..
        } = *args;
        let repo = match target {
            SpawnTarget::InPlace { dir } => {
                let started=format!("Worker {id} started in {} in place. Writes to shared files, including any nested chat store, persist after close.",dir.display());
                return Ok(Prepared {
                    worktree: dir.clone(),
                    site: None,
                    base_sha: None,
                    git: None,
                    started: with_start_warning(
                        with_start_warning(started, model_warning),
                        version_warning,
                    ),
                });
            }
            SpawnTarget::Cwd { repo }
            | SpawnTarget::Repo { repo }
            | SpawnTarget::Lane { repo, .. } => repo.clone(),
        };
        let (worktree, worktree_dir) = match target.lane() {
            Some((lane, _)) => (
                lane.to_path_buf(),
                WorktreeDir {
                    path: repo.clone(),
                    warning: None,
                },
            ),
            None => locate_worktree(&repo, id, self.worktree_dir.as_deref(), config.as_ref())?,
        };
        exclude(&repo, &exclude_lines(harness, &repo, &worktree_dir.path))?;
        let branch = target
            .lane()
            .and_then(|(_, branch)| branch)
            .map_or_else(|| branch_name(id), str::to_string);
        let created_worktree = !worktree.join(".git").exists();
        let created_branch = target.lane().is_none() && !branch_exists(&repo, &branch)?;
        let (via, base_warning) = ensure_worktree(&repo, &worktree, &branch, scheduled, config)?;
        let branch_ref = format!("refs/heads/{branch}");
        let tip = git_value(&repo, &["rev-parse", "--verify", "--quiet", &branch_ref])
            .ok()
            .flatten();
        let merge_base = if created_branch {
            None
        } else {
            resolve_base_branch(&repo, config).ok().and_then(|base| {
                git_value(&repo, &["merge-base", &base.branch, &branch_ref])
                    .ok()
                    .flatten()
            })
        };
        let created_at = spawn_base_sha(created_branch, tip.as_deref(), merge_base.as_deref());
        let site = snapshots_enabled(config.as_ref().ok().map(|config| config.changes.enabled))
            .then(|| self.site(id, &worktree));
        let base_warning =
            format_base_warning(worktree_dir.warning.as_deref(), base_warning.as_ref());
        let warnings = [
            worktree_dir.warning.as_deref(),
            base_warning.as_deref(),
            model_warning,
            version_warning,
        ];
        Ok(Prepared {
            started: started_text(id, &worktree, &branch, &via, &warnings),
            worktree,
            site,
            base_sha: created_at,
            git: Some(GitSetup {
                repo,
                branch,
                created_worktree,
                created_branch,
            }),
        })
    }
}

impl GitSetup {
    pub(super) fn launch(&self, workers: &Workers, launch: &Launch) -> io::Result<String> {
        if let Some(changes) = launch.site.and_then(WorkerChanges::open) {
            changes.prepare_fresh();
            changes.snapshot_turn_or_warn();
        }
        if launch.scheduled {
            guard::apply(&self.repo, launch.worktree)?;
        }
        workers.launch(launch)
    }

    pub(super) fn rollback(
        &self,
        workers: &Workers,
        launch: &Launch,
        error: io::Error,
    ) -> io::Error {
        warn_if_err(
            workers.clear_changes(launch.id, launch.worktree),
            "Failed to clear worker snapshots",
        );
        let footprint = SpawnFootprint {
            created_worktree: self.created_worktree,
            created_branch: self.created_branch,
            harness_running: workers.harness_running(launch),
            commits_past_base: launch
                .base_sha
                .as_deref()
                .and_then(|start| commits_past(&self.repo, start, &self.branch)),
        };
        let failures = roll_back(&self.repo, launch, &rollback_plan(&footprint));
        io::Error::other(rollback_report(&error.to_string(), &failures))
    }
}

fn commits_past(repo: &Path, start: &str, branch: &str) -> Option<u64> {
    git_value(
        repo,
        &["rev-list", "--count", &format!("{start}..{branch}")],
    )
    .ok()
    .flatten()
    .and_then(|count| count.parse().ok())
}

fn roll_back(repo: &Path, launch: &Launch, plan: &Rollback) -> Vec<String> {
    let mut failures = Vec::new();
    if plan.remove_worktree {
        let removed = run(tool_command("git")
            .arg("-C")
            .arg(repo)
            .args(["worktree", "remove"])
            .arg(launch.worktree));
        if let Err(e) = removed {
            failures.push(format!(
                "could not remove {}: {e}",
                launch.worktree.display()
            ));
            return failures;
        }
    }
    if plan.delete_branch {
        let branch = branch_name(launch.id);
        if let Err(e) = run(tool_command("git")
            .arg("-C")
            .arg(repo)
            .args(["branch", "-D", &branch]))
        {
            failures.push(format!("could not delete branch {branch}: {e}"));
        }
    }
    failures
}
