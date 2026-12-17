use super::{git_value, repo_root, run};
use crate::tool_path::tool_command;
use ralph_core::worker::{
    parse_worktree_entries, resolve_target, spawn_record_path, SpawnRecord, SpawnTarget,
    TargetFacts, TargetRequest, WorktreeEntry,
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

pub(crate) fn read_spawn(store: &Path, id: &str) -> io::Result<Option<SpawnRecord>> {
    let key = ralph_core::worker::WorkerId::parse(id).map_err(io::Error::other)?;
    match fs::read_to_string(spawn_record_path(store, key.as_str())) {
        Ok(raw) => serde_json::from_str(&raw)
            .map(Some)
            .map_err(io::Error::other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

impl super::Workers {
    pub(crate) fn resume_git(
        store: &Path,
        id: &str,
        agent: &str,
        session: &ralph_core::worker::SessionRecord,
    ) -> Result<bool, String> {
        use ralph_core::worker::SpawnPlacement;
        let Some(record) = read_spawn(store, id).map_err(|e| e.to_string())? else {
            return if session.scheduled {
                Err("scheduled worker has no spawn record".into())
            } else {
                Ok(false)
            };
        };
        if record.harness.is_some_and(|kind| kind.as_str() != agent) {
            return Err("worker harness differs from the spawn record".into());
        }
        let SpawnPlacement::InPlace { dir } = record.placement else {
            return Ok(true);
        };
        if session.scheduled || !matches!(agent, "agy" | "codex" | "claude") {
            return Err("worker cannot resume in place".into());
        }
        if session.inbox.parent() != Some(store)
            || !dir.is_absolute()
            || session.cwd != dir
            || !dir.is_dir()
            || fs::canonicalize(&dir).as_ref().ok() != Some(&dir)
        {
            return Err("in-place worker directory changed or disappeared".into());
        }
        Ok(false)
    }
}

pub(crate) fn locate_repo(record: &SpawnRecord) -> io::Result<PathBuf> {
    use ralph_core::worker::SpawnPlacement::*;
    match &record.placement {
        Repo { repo } | Lane { repo, .. } => Ok(repo.clone()),
        InPlace { .. } => Err(io::Error::other(
            "an in-place worker has no managed repository",
        )),
        Cwd | CwdLane { .. } => repo_root(),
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
    fn a_dirty_lane_survives_close() {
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

    fn shared_record(store: &Path) -> PathBuf {
        let path = spawn_record_path(store, "shared");
        let record = SpawnRecord {
            placement: ralph_core::worker::SpawnPlacement::InPlace { dir: store.into() },
            ..SpawnRecord::new(None, None, HarnessId::Codex, 42)
        };
        crate::cursor_owner::write_file(&path, &encode_spawn_record(&record).unwrap()).unwrap();
        path
    }

    #[test]
    fn missing_records_allow_only_owned_stop_even_on_abandon() {
        let dir = tempfile::tempdir().unwrap();
        let marker = ralph_core::worker::sent_path(dir.path(), "shared");
        crate::cursor_owner::write_file(&marker, "keep").unwrap();
        let workers = workers_in(dir.path());
        for abandon in [false, true] {
            assert!(matches!(
                workers.close("shared", abandon).unwrap(),
                crate::workers::CloseOutcome::StoppedOnly(_)
            ));
            assert!(marker.exists());
        }
    }

    #[test]
    fn another_chat_cannot_stop_the_worker() {
        let dir = tempfile::tempdir().unwrap();
        let files = ralph_core::worker::HandoffFiles::codex(dir.path(), "shared");
        crate::cursor_owner::write_file(
            &files.owner,
            r#"{"chat_pid":1,"chat_start":"x","group":1,"group_start":"x"}"#,
        )
        .unwrap();
        assert!(workers_in(dir.path()).close("shared", true).is_err());
        assert!(!files.close.exists());
        assert!(files.owner.exists());
    }

    #[test]
    fn failed_stop_keeps_the_record_for_retry() {
        let dir = tempfile::tempdir().unwrap();
        let path = shared_record(dir.path());
        let files = ralph_core::worker::HandoffFiles::codex(dir.path(), "shared");
        crate::cursor_owner::claim_owner(&files.owner).unwrap();
        fs::create_dir_all(&files.close).unwrap();
        let workers = workers_in(dir.path());
        assert!(workers.close("shared", true).is_err());
        assert!(path.exists());
        fs::remove_file(files.owner).unwrap();
        workers.close("shared", true).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn a_second_close_cannot_prune_a_same_id_branch() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        init_repo(&repo);
        git(&repo, &["branch", "worker/shared"]);
        shared_record(&repo);
        let workers = workers_in(&repo);
        workers.close("shared", true).unwrap();
        assert!(matches!(
            workers.close("shared", true).unwrap(),
            crate::workers::CloseOutcome::StoppedOnly(_)
        ));
        assert!(branch_exists(&repo, "worker/shared").unwrap());
    }

    #[test]
    fn a_bad_record_is_not_absent() {
        let dir = tempfile::tempdir().unwrap();
        let path = shared_record(dir.path());
        fs::write(path, "bad").unwrap();
        assert!(workers_in(dir.path()).close("shared", false).is_err());
    }
}
