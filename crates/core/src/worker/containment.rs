use super::{Sandbox, SandboxMode};
use std::path::{Path, PathBuf};

pub const SCRATCH_DIR: &str = "ralph-tmp";
const SHARED_GIT_PATHS: [&str; 4] = ["objects", "refs", "logs", "packed-refs"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WritePaths {
    pub git: Vec<PathBuf>,
    pub scratch: PathBuf,
}

pub fn write_paths(common: &Path, git_dir: &Path) -> Result<WritePaths, String> {
    if git_dir == common {
        return Err(format!(
            "{} is not a linked worktree's git directory",
            git_dir.display()
        ));
    }
    let mut git: Vec<PathBuf> = SHARED_GIT_PATHS.map(|path| common.join(path)).into();
    git.push(git_dir.to_path_buf());
    Ok(WritePaths {
        git,
        scratch: git_dir.join(SCRATCH_DIR),
    })
}

pub fn codex_sandbox(
    mode: Option<SandboxMode>,
    common: &Path,
    contained: Option<&WritePaths>,
) -> Sandbox {
    match (mode, contained) {
        (Some(SandboxMode::WorkspaceWrite), Some(paths)) => Sandbox {
            mode,
            writable_roots: paths.git.clone(),
            scratch: Some(paths.scratch.clone()),
        },
        (Some(SandboxMode::WorkspaceWrite), None) => Sandbox {
            mode,
            writable_roots: vec![common.to_path_buf()],
            scratch: None,
        },
        _ => Sandbox {
            mode,
            ..Sandbox::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> WritePaths {
        write_paths(Path::new("/r/.git"), Path::new("/r/.git/worktrees/w")).unwrap()
    }

    #[test]
    fn write_paths_cover_objects_refs_logs_and_own_gitdir() {
        assert_eq!(
            paths().git,
            [
                "/r/.git/objects",
                "/r/.git/refs",
                "/r/.git/logs",
                "/r/.git/packed-refs",
                "/r/.git/worktrees/w"
            ]
            .map(PathBuf::from)
        );
        assert_eq!(paths().scratch, Path::new("/r/.git/worktrees/w/ralph-tmp"));
    }

    #[test]
    fn write_paths_leave_config_hooks_and_guard_dir_out() {
        let paths = paths();
        assert!(!paths.git.is_empty());
        for path in &paths.git {
            assert_ne!(path, Path::new("/r/.git"));
            for shared in ["config", "hooks", "info", super::super::HOOKS_DIR] {
                assert!(
                    !path.starts_with(Path::new("/r/.git").join(shared)),
                    "{path:?}"
                );
            }
        }
    }

    #[test]
    fn a_main_checkout_has_no_write_paths() {
        assert!(write_paths(Path::new("/r/.git"), Path::new("/r/.git")).is_err());
    }

    #[test]
    fn scheduled_codex_roots_are_git_paths_not_common_dir() {
        let paths = paths();
        let sandbox = codex_sandbox(
            Some(SandboxMode::WorkspaceWrite),
            Path::new("/r/.git"),
            Some(&paths),
        );
        assert_eq!(sandbox.writable_roots, paths.git);
        assert_eq!(sandbox.scratch, Some(paths.scratch));
    }

    #[test]
    fn attended_codex_sandbox_is_unchanged() {
        let sandbox = codex_sandbox(
            Some(SandboxMode::WorkspaceWrite),
            Path::new("/r/.git"),
            None,
        );
        assert_eq!(sandbox.writable_roots, [PathBuf::from("/r/.git")]);
        assert_eq!(sandbox.scratch, None);
        for mode in [None, Some(SandboxMode::ReadOnly)] {
            let sandbox = codex_sandbox(mode, Path::new("/r/.git"), Some(&paths()));
            assert!(sandbox.writable_roots.is_empty());
            assert_eq!(sandbox.scratch, None);
        }
    }
}
