use super::*;
use std::path::{Path, PathBuf};
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-C", &dir.to_string_lossy()])
        .args(args)
        .envs([
            ("GIT_AUTHOR_NAME", "ralph-test"),
            ("GIT_AUTHOR_EMAIL", "ralph@example.test"),
            ("GIT_COMMITTER_NAME", "ralph-test"),
            ("GIT_COMMITTER_EMAIL", "ralph@example.test"),
        ])
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(repo: &Path, name: &str, body: &str) -> String {
    fs::write(repo.join(name), body).unwrap();
    git(repo, &["add", name]);
    git(repo, &["commit", "-m", name]);
    git(repo, &["rev-parse", "HEAD"])
}

struct Fx {
    _dir: tempfile::TempDir,
    bare: PathBuf,
    seed: PathBuf,
    repo: PathBuf,
    v1: String,
    v2: String,
}

fn setup_master_remote(cloned: bool) -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let (bare, seed, repo) = (
        dir.path().join("origin.git"),
        dir.path().join("seed"),
        dir.path().join("repo"),
    );
    fs::create_dir_all(&bare).unwrap();
    fs::create_dir_all(&seed).unwrap();
    git(&bare, &["init", "--bare", "--initial-branch=master"]);
    git(&seed, &["init", "--initial-branch=master"]);
    git(&seed, &["remote", "add", "origin", &bare.to_string_lossy()]);
    let v1 = commit(&seed, "a.txt", "one\n");
    git(&seed, &["push", "-u", "origin", "master"]);
    if cloned {
        assert!(Command::new("git")
            .args(["clone", &bare.to_string_lossy(), &repo.to_string_lossy()])
            .status()
            .unwrap()
            .success());
    } else {
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "--initial-branch=master"]);
        git(&repo, &["remote", "add", "origin", &bare.to_string_lossy()]);
        git(&repo, &["fetch", "origin"]);
        git(&repo, &["checkout", "-b", "master", "origin/master"]);
        let _ = Command::new("git")
            .args([
                "-C",
                &repo.to_string_lossy(),
                "symbolic-ref",
                "-d",
                "refs/remotes/origin/HEAD",
            ])
            .status();
    }
    let v2 = commit(&seed, "a.txt", "two\n");
    git(&seed, &["push", "origin", "master"]);
    Fx {
        _dir: dir,
        bare,
        seed,
        repo,
        v1,
        v2,
    }
}

fn spawn_wt(
    repo: &Path,
    name: &str,
    scheduled: bool,
    cfg: &Result<AppConfig, String>,
) -> io::Result<(PathBuf, WorktreeVia, Option<ConfigSkippedWarning>)> {
    let wt = repo.join(format!(".worktrees/{name}"));
    let (via, warn) = ensure_worktree(repo, &wt, &format!("worker/{name}"), scheduled, cfg)?;
    Ok((wt, via, warn))
}

#[test]
fn scheduled_worktree_cuts_from_fetched_origin_master_not_stale_head() {
    let fx = setup_master_remote(true);
    let (wt, via, warn) = spawn_wt(&fx.repo, "sched-nightly", true, &Ok(AppConfig::new())).unwrap();
    assert!(matches!(via, WorktreeVia::Git { .. } | WorktreeVia::Wt));
    assert_eq!(warn, None);
    assert_eq!(git(&wt, &["rev-parse", "HEAD"]), fx.v2);
    assert_eq!(git(&fx.repo, &["rev-parse", "HEAD"]), fx.v1);
}

#[test]
fn scheduled_worktree_recovers_missing_origin_head_via_set_head_auto() {
    let fx = setup_master_remote(false);
    let (wt, via, _) = spawn_wt(&fx.repo, "sched-recover", true, &Ok(AppConfig::new())).unwrap();
    assert!(matches!(via, WorktreeVia::Git { .. } | WorktreeVia::Wt));
    assert_eq!(git(&wt, &["rev-parse", "HEAD"]), fx.v2);
    assert_eq!(
        git(&fx.repo, &["symbolic-ref", "refs/remotes/origin/HEAD"]),
        "refs/remotes/origin/master"
    );
}

#[test]
fn scheduled_worktree_honors_worker_base_and_rejects_invalid_or_unset_head() {
    let fx = setup_master_remote(false);
    git(&fx.seed, &["checkout", "-b", "develop"]);
    let dev = commit(&fx.seed, "dev.txt", "d\n");
    git(&fx.seed, &["push", "origin", "develop"]);
    let mut cfg = AppConfig::new();
    cfg.chat.worker_base = Some("develop".into());
    let (wt, _, _) = spawn_wt(&fx.repo, "sched-dev", true, &Ok(cfg)).unwrap();
    assert_eq!(git(&wt, &["rev-parse", "HEAD"]), dev);

    let mut bad = AppConfig::new();
    bad.chat.worker_base = Some("--orphan".into());
    let err = spawn_wt(&fx.repo, "sched-bad", true, &Ok(bad)).unwrap_err();
    assert!(err.to_string().contains("--orphan"), "{err}");

    git(&fx.bare, &["symbolic-ref", "HEAD", "refs/heads/unborn"]);
    let _ = Command::new("git")
        .args([
            "-C",
            &fx.repo.to_string_lossy(),
            "symbolic-ref",
            "-d",
            "refs/remotes/origin/HEAD",
        ])
        .status();
    let err = spawn_wt(&fx.repo, "sched-none", true, &Ok(AppConfig::new())).unwrap_err();
    assert!(err.to_string().contains("origin/HEAD is unset"), "{err}");
}

#[test]
fn existing_scheduled_worktree_skips_fetch_and_config_warning_is_not_duplicated() {
    let fx = setup_master_remote(true);
    let (_, _, warn) = spawn_wt(&fx.repo, "sched-cfg", true, &Err("bad toml".into())).unwrap();
    let warn = warn.expect("expected ConfigSkippedWarning");
    assert_eq!(warn.chosen.as_str(), "origin/master");
    let dedup = format_base_warning(
        Some("Warning: [chat] worktree_dir was skipped"),
        Some(&warn),
    );
    assert!(!dedup.unwrap().contains("bad toml"));
    assert!(format_base_warning(None, Some(&warn))
        .unwrap()
        .contains("bad toml"));

    git(
        &fx.repo,
        &["remote", "set-url", "origin", "/nonexistent/origin.git"],
    );
    let (_, via, warn) = spawn_wt(&fx.repo, "sched-cfg", true, &Ok(AppConfig::new())).unwrap();
    assert_eq!(via, WorktreeVia::Existing);
    assert_eq!(warn, None);
}

#[test]
fn interactive_worktree_still_branches_from_head_without_fetching() {
    let fx = setup_master_remote(true);
    let (wt, via, warn) =
        spawn_wt(&fx.repo, "interactive-1", false, &Ok(AppConfig::new())).unwrap();
    assert!(matches!(via, WorktreeVia::Git { .. } | WorktreeVia::Wt));
    assert_eq!(warn, None);
    assert_eq!(git(&wt, &["rev-parse", "HEAD"]), fx.v1);
}
