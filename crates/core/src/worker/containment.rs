use super::{Sandbox, SandboxMode, HOOKS_DIR};
use crate::chat::mcptools_ask_settings;
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};

pub const SCRATCH_DIR: &str = "ralph-tmp";
pub const CURSOR_SANDBOX_FILE: &str = ".cursor/sandbox.json";
pub const AGY_SETTINGS_FILE: &str = ".gemini/antigravity-cli/settings.json";
const SHARED_GIT_PATHS: [&str; 4] = ["objects", "refs", "logs", "packed-refs"];
const PROTECTED_GIT_PATHS: [&str; 6] = [HOOKS_DIR, "config", "hooks", "info", "HEAD", "index"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WritePaths {
    pub git: Vec<PathBuf>,
    pub protected: Vec<PathBuf>,
    pub scratch: PathBuf,
}

pub fn write_paths(
    common: &Path,
    git_dir: &Path,
    worktree_git_dirs: &[PathBuf],
) -> Result<WritePaths, String> {
    if git_dir == common {
        return Err(format!(
            "{} is not a linked worktree's git directory",
            git_dir.display()
        ));
    }
    let mut git: Vec<PathBuf> = SHARED_GIT_PATHS.map(|path| common.join(path)).into();
    git.push(git_dir.to_path_buf());
    let others = worktree_git_dirs
        .iter()
        .filter(|dir| dir.file_name() != git_dir.file_name())
        .cloned();
    let protected = PROTECTED_GIT_PATHS
        .map(|path| common.join(path))
        .into_iter()
        .chain(others)
        .collect();
    Ok(WritePaths {
        git,
        protected,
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

pub fn claude_contained_settings(paths: &WritePaths, attachments: &Path) -> Value {
    let mut deny_write = vec![attachments.to_path_buf()];
    deny_write.extend(paths.protected.iter().cloned());
    let mut settings = mcptools_ask_settings();
    settings["permissions"]["blockWritesOutsideWorkingDirectories"] = json!(true);
    settings["permissions"]["deny"] = json!([format!("Edit(/{}/**)", attachments.display())]);
    settings["sandbox"] = json!({
        "enabled": true,
        "failIfUnavailable": true,
        "allowUnsandboxedCommands": false,
        "autoAllowBashIfSandboxed": true,
        "filesystem": { "allowWrite": paths.git, "denyWrite": deny_write },
    });
    settings
}

pub fn inside(path: &Path, root: &Path) -> bool {
    path.is_absolute()
        && !path
            .components()
            .any(|component| component == Component::ParentDir)
        && path.starts_with(root)
}

pub fn cursor_sandbox_policy(paths: &WritePaths) -> String {
    json!({
        "type": "workspace_readwrite",
        "additionalReadwritePaths": paths.git,
        "disableTmpWrite": true,
    })
    .to_string()
}

pub fn agy_terminal_sandbox(settings: Option<&str>) -> Result<(), String> {
    let enabled = settings
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .is_some_and(|settings| settings["enableTerminalSandbox"] == true);
    if enabled {
        Ok(())
    } else {
        Err(format!(
            "a scheduled agy worker needs \"enableTerminalSandbox\": true in ~/{AGY_SETTINGS_FILE}; ralph will not run agy unattended without its terminal sandbox"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> WritePaths {
        write_paths(
            Path::new("/r/.git"),
            Path::new("/r/.git/worktrees/w"),
            &["/r/.git/worktrees/w", "/r/.git/worktrees/other"].map(PathBuf::from),
        )
        .unwrap()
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
        assert!(write_paths(Path::new("/r/.git"), Path::new("/r/.git"), &[]).is_err());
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

    fn claude_settings() -> Value {
        claude_contained_settings(&paths(), Path::new("/a"))
    }

    #[test]
    fn scheduled_claude_settings_block_outside_writes() {
        let permissions = &claude_settings()["permissions"];
        assert_eq!(permissions["blockWritesOutsideWorkingDirectories"], true);
        assert_eq!(permissions["deny"], json!(["Edit(//a/**)"]));
    }

    #[test]
    fn scheduled_claude_sandbox_refuses_unsandboxed_commands() {
        let sandbox = &claude_settings()["sandbox"];
        assert_eq!(sandbox["enabled"], true);
        assert_eq!(sandbox["failIfUnavailable"], true);
        assert_eq!(sandbox["allowUnsandboxedCommands"], false);
        assert_eq!(sandbox["autoAllowBashIfSandboxed"], true);
        assert_eq!(sandbox["filesystem"]["allowWrite"], json!(paths().git));
    }

    #[test]
    fn scheduled_claude_sandbox_denies_the_shared_git_control_paths() {
        assert_eq!(
            claude_settings()["sandbox"]["filesystem"]["denyWrite"],
            json!([
                "/a",
                "/r/.git/ralph-schedule-hooks",
                "/r/.git/config",
                "/r/.git/hooks",
                "/r/.git/info",
                "/r/.git/HEAD",
                "/r/.git/index",
                "/r/.git/worktrees/other"
            ])
        );
    }

    #[test]
    fn protected_paths_never_cover_a_path_a_commit_needs() {
        let paths = paths();
        assert!(!paths.protected.is_empty());
        for path in &paths.protected {
            assert!(
                !paths.git.iter().any(|git| git.starts_with(path)),
                "{path:?}"
            );
        }
    }

    #[test]
    fn scheduled_claude_keeps_mcptools_ask_rules() {
        assert_eq!(
            claude_settings()["permissions"]["ask"],
            mcptools_ask_settings()["permissions"]["ask"]
        );
    }

    #[test]
    fn inside_rejects_dotdot_and_sibling_prefix() {
        let root = Path::new("/r/w");
        assert!(inside(Path::new("/r/w/src/a.rs"), root));
        assert!(inside(root, root));
        assert!(!inside(Path::new("/r/w/../x"), root));
        assert!(!inside(Path::new("/r/w2/a.rs"), root));
        assert!(!inside(Path::new("/etc/hosts"), root));
        assert!(!inside(Path::new("src/a.rs"), root));
    }

    #[test]
    fn cursor_sandbox_policy_grants_only_git_paths_and_no_tmp() {
        let policy: Value = serde_json::from_str(&cursor_sandbox_policy(&paths())).unwrap();
        assert_eq!(
            policy,
            json!({
                "type": "workspace_readwrite",
                "additionalReadwritePaths": paths().git,
                "disableTmpWrite": true,
            })
        );
    }

    #[test]
    fn agy_schedule_without_terminal_sandbox_is_refused() {
        for settings in [
            None,
            Some("not json"),
            Some(r#"{"model":"m"}"#),
            Some(r#"{"enableTerminalSandbox":false}"#),
            Some(r#"{"enableTerminalSandbox":"true"}"#),
        ] {
            let refused = agy_terminal_sandbox(settings);
            assert!(
                refused
                    .as_ref()
                    .is_err_and(|error| error.contains("enableTerminalSandbox")),
                "{settings:?} {refused:?}"
            );
        }
    }

    #[test]
    fn agy_schedule_with_terminal_sandbox_is_allowed() {
        assert_eq!(
            agy_terminal_sandbox(Some(r#"{"enableTerminalSandbox":true}"#)),
            Ok(())
        );
    }
}
