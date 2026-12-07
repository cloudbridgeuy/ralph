use super::*;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ClaudeShell {
    #[default]
    Zsh,
}

impl ClaudeShell {
    pub fn program(self) -> &'static str {
        match self {
            Self::Zsh => "zsh",
        }
    }

    pub fn login_flags(self) -> &'static str {
        "-lic"
    }
}

pub struct ClaudeWorkerArgs<'a> {
    pub store: &'a Path,
    pub mcp_config: &'a Path,
    pub settings: &'a Path,
    pub permission_mode: ClaudeMode,
    pub attachments: &'a Path,
    pub task_dir: &'a Path,
    pub model: Option<&'a str>,
    pub scheduled: bool,
    pub shell: ClaudeShell,
    pub config_dir: Option<&'a Path>,
    pub copied: &'a [String],
}

pub fn worker_launch(args: &ClaudeWorkerArgs) -> Vec<String> {
    let permission_mode = if args.scheduled {
        SCHEDULED_PERMISSION_MODE
    } else {
        args.permission_mode
    };
    let mut command: Vec<String> = [
        args.shell.program(),
        args.shell.login_flags(),
        r#"exec "$0" "$@""#,
    ]
    .map(str::to_string)
    .to_vec();
    let (key, inbox) = inbox_env(args.store);
    command.extend(["env".to_string(), format!("{key}={}", inbox.display())]);
    if let Some(dir) = args.config_dir {
        command.push(format!("CLAUDE_CONFIG_DIR={}", dir.to_string_lossy()));
    }
    command.extend(
        [
            "claude",
            "--permission-mode",
            permission_mode.as_str(),
            "--mcp-config",
            &args.mcp_config.to_string_lossy(),
            "--strict-mcp-config",
            "--allowedTools",
            &allowed_tools(args.copied),
            "--settings",
            &args.settings.to_string_lossy(),
            "--add-dir",
            &args.attachments.to_string_lossy(),
            "--add-dir",
            &args.task_dir.to_string_lossy(),
        ]
        .map(str::to_string),
    );
    if args.scheduled {
        command.extend(scheduled_disallowed_args(args.copied));
    }
    command.extend(["--append-system-prompt", worker_prompt(args.scheduled)].map(str::to_string));
    if let Some(model) = args.model {
        command.extend(["--model".to_string(), model.to_string()]);
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claude_args(model: Option<&str>) -> ClaudeWorkerArgs<'_> {
        ClaudeWorkerArgs {
            store: Path::new("/s"),
            mcp_config: Path::new("/s/workers/A.json"),
            settings: Path::new("/s/workers/A.settings.json"),
            permission_mode: ClaudeMode::Auto,
            attachments: Path::new("/s/attachments"),
            task_dir: Path::new("/s/workers/A.task"),
            model,
            scheduled: false,
            shell: ClaudeShell::Zsh,
            config_dir: None,
            copied: &[],
        }
    }

    #[test]
    fn claude_shell_names_program_and_login_flags() {
        assert_eq!(ClaudeShell::default(), ClaudeShell::Zsh);
        assert_eq!(ClaudeShell::Zsh.program(), "zsh");
        assert_eq!(ClaudeShell::Zsh.login_flags(), "-lic");
    }

    #[test]
    fn worker_launch_adds_the_task_dir_once_beside_attachments() {
        let args = worker_launch(&claude_args(None));
        let dirs: Vec<&String> = args
            .windows(2)
            .filter(|pair| pair[0] == "--add-dir")
            .map(|pair| &pair[1])
            .collect();
        assert_eq!(dirs, ["/s/attachments", "/s/workers/A.task"]);
    }

    #[test]
    fn worker_launch_ends_with_the_model() {
        let args = worker_launch(&claude_args(Some("opus")));
        assert_eq!(args[args.len() - 2..], ["--model", "opus"]);
    }

    #[test]
    fn worker_launch_omits_model_flag_when_unset() {
        let args = worker_launch(&claude_args(None));
        assert!(!args.iter().any(|arg| arg == "--model"));
    }

    #[test]
    fn worker_launch_sets_inbox_after_the_login_shell() {
        let args = worker_launch(&claude_args(None));
        assert_eq!(&args[3..6], ["env", "RALPH_INBOX=/s/inbox", "claude"]);
    }

    #[test]
    fn worker_inbox_assignment_is_one_argument_after_the_login_shell() {
        let args = worker_launch(&ClaudeWorkerArgs {
            store: Path::new("/chat's store"),
            ..claude_args(None)
        });
        assert_eq!(&args[..2], ["zsh", "-lic"]);
        assert_eq!(
            &args[3..6],
            ["env", "RALPH_INBOX=/chat's store/inbox", "claude"]
        );
    }

    #[test]
    fn worker_launch_runs_claude_through_zsh() {
        let args = worker_launch(&claude_args(None));
        assert_eq!(args[..2], ["zsh", "-lic"]);
        assert_eq!(
            args[5..17],
            [
                "claude",
                "--permission-mode",
                "auto",
                "--mcp-config",
                "/s/workers/A.json",
                "--strict-mcp-config",
                "--allowedTools",
                "mcp__ralph-worker__report,mcp__ralph-worker__set_status",
                "--settings",
                "/s/workers/A.settings.json",
                "--add-dir",
                "/s/attachments"
            ]
        );
    }

    #[test]
    fn worker_launch_output_is_exactly_the_tmux_launch_vector() {
        let args = worker_launch(&claude_args(None));
        assert_eq!(
            args,
            vec![
                "zsh".to_string(),
                "-lic".to_string(),
                r#"exec "$0" "$@""#.to_string(),
                "env".to_string(),
                "RALPH_INBOX=/s/inbox".to_string(),
                "claude".to_string(),
                "--permission-mode".to_string(),
                "auto".to_string(),
                "--mcp-config".to_string(),
                "/s/workers/A.json".to_string(),
                "--strict-mcp-config".to_string(),
                "--allowedTools".to_string(),
                "mcp__ralph-worker__report,mcp__ralph-worker__set_status".to_string(),
                "--settings".to_string(),
                "/s/workers/A.settings.json".to_string(),
                "--add-dir".to_string(),
                "/s/attachments".to_string(),
                "--add-dir".to_string(),
                "/s/workers/A.task".to_string(),
                "--append-system-prompt".to_string(),
                WORKER_PROMPT.to_string(),
            ]
        );
    }

    #[test]
    fn worker_launch_allows_each_copied_server_before_a_flag() {
        let copied = ["mcptools".to_string(), "docs".to_string()];
        let args = worker_launch(&ClaudeWorkerArgs {
            copied: &copied,
            ..claude_args(None)
        });
        let at = args.iter().position(|arg| arg == "--allowedTools").unwrap();
        assert_eq!(
            args[at + 1],
            "mcp__ralph-worker__report,mcp__ralph-worker__set_status,mcp__mcptools__find_tools,mcp__docs__*"
        );
        assert_eq!(args[at + 2], "--settings");
        assert!(args[at + 2].starts_with("--"));
    }

    fn disallowed(args: &[String]) -> Vec<&str> {
        let at = args
            .iter()
            .position(|arg| arg == "--disallowedTools")
            .unwrap();
        args[at + 1..]
            .iter()
            .take_while(|arg| !arg.starts_with("--"))
            .map(String::as_str)
            .collect()
    }

    #[test]
    fn a_scheduled_worker_denies_the_mcptools_runners() {
        let copied = ["mcptools".to_string()];
        let args = worker_launch(&ClaudeWorkerArgs {
            scheduled: true,
            copied: &copied,
            ..claude_args(None)
        });
        assert_eq!(
            disallowed(&args),
            [
                "Bash(git push:*)",
                "Bash(gh pr:*)",
                "Bash(gh api:*)",
                "mcp__mcptools__execute",
                "mcp__mcptools__call_tool"
            ]
        );
    }

    #[test]
    fn a_scheduled_worker_without_mcptools_denies_only_the_git_tools() {
        let args = worker_launch(&ClaudeWorkerArgs {
            scheduled: true,
            ..claude_args(None)
        });
        assert_eq!(disallowed(&args).len(), 3);
        let copied = ["mcptools".to_string()];
        let interactive = worker_launch(&ClaudeWorkerArgs {
            copied: &copied,
            ..claude_args(None)
        });
        assert!(!interactive.contains(&"--disallowedTools".into()));
    }

    #[test]
    fn worker_launch_is_strict_right_after_the_mcp_config() {
        let args = worker_launch(&claude_args(None));
        let at = args.iter().position(|arg| arg == "--mcp-config").unwrap();
        assert_eq!(args[at + 1], "/s/workers/A.json");
        assert_eq!(args[at + 2], "--strict-mcp-config");
    }
}
