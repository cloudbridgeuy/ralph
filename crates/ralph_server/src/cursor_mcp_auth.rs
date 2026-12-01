use crate::private_file::check_path;
use ralph_core::cursor_leftovers::cursor_slug;
use ralph_core::cursor_mcp_auth::{merge_mcp_auth, AuthSource};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const MCP_AUTH_FILE: &str = "mcp-auth.json";

fn project_auth_path(projects_base: &Path, workspace: &Path) -> PathBuf {
    let real = fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    projects_base
        .join(cursor_slug(&real.to_string_lossy()))
        .join(MCP_AUTH_FILE)
}

fn read_auth_file(path: &Path) -> Option<(Option<SystemTime>, String)> {
    let text = fs::read_to_string(path).ok()?;
    let modified = fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok());
    Some((modified, text))
}

fn is_fresher(source: Option<SystemTime>, target: Option<SystemTime>) -> bool {
    match (source, target) {
        (Some(s), Some(t)) => s > t,
        (_, None) => true,
        (None, Some(_)) => false,
    }
}

fn write_private_atomic(path: &Path, text: &str) -> io::Result<()> {
    check_path(path)?;
    let Some(parent) = path.parent() else {
        return Err(io::Error::other("mcp-auth path has no parent directory"));
    };
    if !parent.exists() {
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
        }
    }
    let mut tmp = tempfile::Builder::new()
        .prefix(".mcp-auth.")
        .suffix(".tmp")
        .tempfile_in(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    tmp.write_all(text.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|err| err.error)?;
    Ok(())
}

pub(crate) fn seed_cursor_mcp_auth(home: &Path, worktree: &Path) -> io::Result<bool> {
    seed_cursor_mcp_auth_in(&home.join(".cursor/projects"), worktree)
}

fn seed_cursor_mcp_auth_in(projects_base: &Path, worktree: &Path) -> io::Result<bool> {
    if !projects_base.is_dir() {
        return Ok(false);
    }
    let target = project_auth_path(projects_base, worktree);
    let target_file = read_auth_file(&target);
    let target_mtime = target_file.as_ref().and_then(|(mtime, _)| *mtime);

    let mut siblings: Vec<(Option<SystemTime>, String)> = fs::read_dir(projects_base)?
        .flatten()
        .map(|entry| entry.path().join(MCP_AUTH_FILE))
        .filter(|path| *path != target)
        .filter_map(|path| read_auth_file(&path))
        .collect();
    siblings.sort_by_key(|b| std::cmp::Reverse(b.0));

    let sources: Vec<AuthSource<'_>> = siblings
        .iter()
        .map(|(mtime, text)| AuthSource {
            text,
            fresher_than_target: is_fresher(*mtime, target_mtime),
        })
        .collect();

    let Some(merged) = merge_mcp_auth(
        target_file.as_ref().map(|(_, text)| text.as_str()),
        &sources,
    ) else {
        return Ok(false);
    };
    write_private_atomic(&target, &merged)?;
    Ok(true)
}

pub(crate) fn sync_cursor_mcp_auth_back(
    home: &Path,
    worktree: &Path,
    repo: Option<&Path>,
) -> io::Result<usize> {
    let mut targets = vec![home];
    if let Some(repo) = repo {
        targets.push(repo);
    }
    sync_cursor_mcp_auth_back_in(&home.join(".cursor/projects"), worktree, &targets)
}

fn sync_cursor_mcp_auth_back_in(
    projects_base: &Path,
    worktree: &Path,
    targets: &[&Path],
) -> io::Result<usize> {
    let source = project_auth_path(projects_base, worktree);
    let Some((source_mtime, source_text)) = read_auth_file(&source) else {
        return Ok(0);
    };

    let mut updated = 0;
    for durable in targets {
        let target = project_auth_path(projects_base, durable);
        if target == source {
            continue;
        }
        let target_file = read_auth_file(&target);
        let target_mtime = target_file.as_ref().and_then(|(mtime, _)| *mtime);
        let auth_source = AuthSource {
            text: &source_text,
            fresher_than_target: is_fresher(source_mtime, target_mtime),
        };
        if let Some(merged) = merge_mcp_auth(
            target_file.as_ref().map(|(_, text)| text.as_str()),
            &[auth_source],
        ) {
            write_private_atomic(&target, &merged)?;
            updated += 1;
        }
    }
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::time::Duration;

    fn write_auth(dir: &Path, value: Value) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let path = dir.join(MCP_AUTH_FILE);
        fs::write(&path, value.to_string()).unwrap();
        path
    }

    #[test]
    fn seeds_worktree_from_newest_sibling_with_0600_mode() {
        let root = tempfile::tempdir().unwrap();
        let projects = root.path().join("projects");
        let worktree = root.path().join("wt-new");
        fs::create_dir_all(&worktree).unwrap();

        let older = write_auth(
            &projects.join("older-project"),
            json!({ "slack": { "tokens": { "access_token": "old-tok" } } }),
        );
        let newer = write_auth(
            &projects.join("newer-project"),
            json!({ "slack": { "tokens": { "access_token": "new-tok" } } }),
        );
        let now = SystemTime::now();
        fs::File::options()
            .write(true)
            .open(&older)
            .unwrap()
            .set_modified(now - Duration::from_secs(60))
            .unwrap();
        fs::File::options()
            .write(true)
            .open(&newer)
            .unwrap()
            .set_modified(now)
            .unwrap();

        assert!(seed_cursor_mcp_auth_in(&projects, &worktree).unwrap());
        let seeded_path = project_auth_path(&projects, &worktree);
        let seeded: Value =
            serde_json::from_str(&fs::read_to_string(&seeded_path).unwrap()).unwrap();
        assert_eq!(seeded["slack"]["tokens"]["access_token"], "new-tok");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&seeded_path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        // Second call is a no-op when nothing changed.
        assert!(!seed_cursor_mcp_auth_in(&projects, &worktree).unwrap());
    }

    #[test]
    fn syncs_refreshed_worktree_tokens_back_to_durable_targets() {
        let root = tempfile::tempdir().unwrap();
        let projects = root.path().join("projects");
        let home_ws = root.path().join("home");
        let repo_ws = root.path().join("repo");
        let wt_ws = root.path().join("wt");
        for dir in [&home_ws, &repo_ws, &wt_ws] {
            fs::create_dir_all(dir).unwrap();
        }

        let now = SystemTime::now();
        let home_auth = project_auth_path(&projects, &home_ws);
        write_auth(
            home_auth.parent().unwrap(),
            json!({ "slack": { "tokens": { "access_token": "old-tok" } } }),
        );
        fs::File::options()
            .write(true)
            .open(&home_auth)
            .unwrap()
            .set_modified(now - Duration::from_secs(60))
            .unwrap();

        let wt_auth = project_auth_path(&projects, &wt_ws);
        write_auth(
            wt_auth.parent().unwrap(),
            json!({ "slack": { "tokens": { "access_token": "refreshed-tok" } } }),
        );
        fs::File::options()
            .write(true)
            .open(&wt_auth)
            .unwrap()
            .set_modified(now)
            .unwrap();

        let updated =
            sync_cursor_mcp_auth_back_in(&projects, &wt_ws, &[&home_ws, &repo_ws]).unwrap();
        assert_eq!(updated, 2);

        for durable in [&home_ws, &repo_ws] {
            let path = project_auth_path(&projects, durable);
            let parsed: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
            assert_eq!(parsed["slack"]["tokens"]["access_token"], "refreshed-tok");
        }
    }

    #[test]
    fn missing_projects_dir_is_a_no_op() {
        let root = tempfile::tempdir().unwrap();
        assert!(!seed_cursor_mcp_auth_in(&root.path().join("missing"), root.path()).unwrap());
    }
}
