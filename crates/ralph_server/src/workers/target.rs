use super::{git_value, repo_root, run, Workers};
use crate::tool_path::tool_command;
use ralph_core::worker::{
    decode_spawn_record, parse_worktree_entries, resolve_target, spawn_record_path, SpawnRecord,
    SpawnTarget, TargetFacts, TargetRequest, WorktreeEntry,
};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub(crate) fn resolve_spawn_target(request: &TargetRequest) -> io::Result<SpawnTarget> {
    resolve_spawn_target_in(&std::env::current_dir()?, request)
}

pub(crate) fn resolve_spawn_target_in(
    cwd: &Path,
    request: &TargetRequest,
) -> io::Result<SpawnTarget> {
    let cwd = fs::canonicalize(cwd)?;
    let repo_real = real_absolute(request.repo);
    let lane_real = real_absolute(request.lane);
    let request = &TargetRequest {
        repo: repo_real.as_deref().or(request.repo),
        lane: lane_real.as_deref().or(request.lane),
    };
    let TargetRequest { repo, lane } = *request;
    let cwd_repo_top = git_toplevel(&cwd);
    let probe = repo
        .or(lane.filter(|lane| Path::new(lane.trim()).is_absolute()))
        .map(|path| cwd.join(path.trim()));
    let repo_top = probe
        .and_then(|path| fs::canonicalize(path).ok())
        .and_then(|path| git_toplevel(&path));
    let entries_root = match (repo, lane) {
        (_, None) => None,
        (Some(_), Some(_)) => repo_top.as_deref(),
        (None, Some(_)) => repo_top.as_deref().or(cwd_repo_top.as_deref()),
    };
    let entries = entries_root.and_then(worktree_entries).unwrap_or_default();
    let facts = TargetFacts {
        cwd_repo_top,
        cwd,
        repo_top,
        entries,
    };
    resolve_target(request, &facts).map_err(io::Error::other)
}

fn git_toplevel(path: &Path) -> Option<PathBuf> {
    let raw = git_value(path, &["rev-parse", "--show-toplevel"])
        .ok()
        .flatten()?;
    Some(fs::canonicalize(&raw).unwrap_or_else(|_| PathBuf::from(raw)))
}

fn worktree_entries(top: &Path) -> Option<Vec<WorktreeEntry>> {
    let listing =
        run(tool_command("git")
            .arg("-C")
            .arg(top)
            .args(["worktree", "list", "--porcelain"]))
        .ok()?;
    Some(
        parse_worktree_entries(&String::from_utf8_lossy(&listing.stdout))
            .into_iter()
            .map(|mut entry| {
                if let Ok(real) = fs::canonicalize(&entry.path) {
                    entry.path = real;
                }
                entry
            })
            .collect(),
    )
}

fn real_absolute(path: Option<&str>) -> Option<String> {
    let path = path?.trim();
    Path::new(path)
        .is_absolute()
        .then(|| fs::canonicalize(path).ok())
        .flatten()
        .map(|real| real.to_string_lossy().into_owned())
}

impl Workers {
    pub(crate) fn spawn_record(&self, id: &str) -> Option<SpawnRecord> {
        fs::read_to_string(spawn_record_path(&self.store_dir, id))
            .ok()
            .and_then(|raw| decode_spawn_record(&raw))
    }
}

pub(crate) fn locate_repo(record: Option<&SpawnRecord>) -> io::Result<PathBuf> {
    use ralph_core::worker::SpawnPlacement::*;
    match record.map(|record| &record.placement) {
        Some(Repo { repo } | Lane { repo, .. }) => Ok(repo.clone()),
        Some(InPlace { .. }) => Err(io::Error::other(
            "an in-place worker has no managed repository",
        )),
        Some(Cwd | CwdLane { .. }) | None => repo_root(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_probe::branch_exists;
    use crate::workers::tests::workers_in;
    use ralph_core::worker::{encode_spawn_record, HarnessId};
    use std::process::Command;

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

    fn init_repo(path: &Path) {
        fs::create_dir_all(path).unwrap();
        git(path, &["init", "-q", "-b", "main"]);
        git(path, &["commit", "-q", "--allow-empty", "-m", "init"]);
    }

    #[test]
    fn resolve_spawn_target_in_reuses_lane_by_branch_and_path_from_repo_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let repo = root.join("repo");
        let lane = repo.join(".worktrees/GUZ-1891");
        init_repo(&repo);
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "worker/GUZ-1891",
                lane.to_str().unwrap(),
            ],
        );

        let expected = SpawnTarget::Lane {
            repo: repo.clone(),
            worktree: lane.clone(),
            branch: Some("worker/GUZ-1891".into()),
        };

        let by_branch = resolve_spawn_target_in(
            &repo,
            &TargetRequest {
                repo: None,
                lane: Some("worker/GUZ-1891"),
            },
        )
        .unwrap();
        assert_eq!(by_branch, expected);

        let by_path = resolve_spawn_target_in(
            &repo,
            &TargetRequest {
                repo: None,
                lane: Some(lane.to_str().unwrap()),
            },
        )
        .unwrap();
        assert_eq!(by_path, expected);
    }

    #[test]
    fn resolve_spawn_target_in_allows_external_worktree_of_cwd_repo_and_refuses_other_repo() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let repo = root.join("repo");
        let ext_lane = root.join("ext-wt/GUZ-1891");
        let other_repo = root.join("other");
        let other_lane = other_repo.join(".worktrees/side");
        init_repo(&repo);
        init_repo(&other_repo);
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "worker/GUZ-1891",
                ext_lane.to_str().unwrap(),
            ],
        );
        git(
            &other_repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "worker/other",
                other_lane.to_str().unwrap(),
            ],
        );

        let expected = SpawnTarget::Lane {
            repo: repo.clone(),
            worktree: ext_lane.clone(),
            branch: Some("worker/GUZ-1891".into()),
        };

        let by_branch = resolve_spawn_target_in(
            &repo,
            &TargetRequest {
                repo: None,
                lane: Some("worker/GUZ-1891"),
            },
        )
        .unwrap();
        assert_eq!(by_branch, expected);

        let by_path = resolve_spawn_target_in(
            &repo,
            &TargetRequest {
                repo: None,
                lane: Some(ext_lane.to_str().unwrap()),
            },
        )
        .unwrap();
        assert_eq!(by_path, expected);

        let refused = resolve_spawn_target_in(
            &repo,
            &TargetRequest {
                repo: None,
                lane: Some(other_lane.to_str().unwrap()),
            },
        )
        .unwrap_err()
        .to_string();
        assert!(refused.contains("outside the chat cwd"), "{refused}");
    }

    #[test]
    fn close_keeps_lane_worktree_and_branch_for_cwd_repo_lane_spawn() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let repo = root.join("repo");
        let store = root.join("store");
        let lane = repo.join(".worktrees/GUZ-1891");
        fs::create_dir_all(&store).unwrap();
        init_repo(&repo);
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "worker/GUZ-1891",
                lane.to_str().unwrap(),
            ],
        );
        git(&lane, &["commit", "-q", "--allow-empty", "-m", "unmerged"]);
        let dirty = lane.join("dirty.txt");
        fs::write(&dirty, "wip\n").unwrap();

        let target = resolve_spawn_target_in(
            &repo,
            &TargetRequest {
                repo: None,
                lane: Some("worker/GUZ-1891"),
            },
        )
        .unwrap();
        let record_path = spawn_record_path(&store, "GUZ-1891");
        fs::create_dir_all(record_path.parent().unwrap()).unwrap();
        let record = SpawnRecord::new(None, None, HarnessId::Claude, 1).with_target(&target);
        fs::write(&record_path, encode_spawn_record(&record).unwrap()).unwrap();

        workers_in(&store).close("GUZ-1891", false).unwrap();

        assert!(lane.join(".git").exists());
        assert!(dirty.exists());
        assert!(branch_exists(&repo, "worker/GUZ-1891").unwrap());
        assert!(!record_path.exists());
    }
}
