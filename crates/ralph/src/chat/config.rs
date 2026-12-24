use super::assemble::Settings;
use super::STORE_ENV;
use crate::cli::ChatArgs;
use crate::config::{
    config_view, effective_now, env_settings, ConfigSnapshot, FileState, Origin, Setting,
};
use ralph_core::chat_draft::editor_argv;
use ralph_core::chat_skills::{resolve_skills, SkillSources};
use ralph_core::claude_leftovers::claude_dir;
use ralph_server::chat::memory::usage_path;
use ralph_server::chat::skills::env_skills;
use ralph_server::config::ChatHarness;
use ralph_server::config::ChatSection;
use ralph_server::paths::{absolute_from, RALPH_CONFIG_DIR_ENV};
use std::io::{self, Write};
use std::path::Path;
use toml::Value;

const CHAT_ENV: [&str; 5] = [
    RALPH_CONFIG_DIR_ENV,
    STORE_ENV,
    "NO_COLOR",
    "VISUAL",
    "EDITOR",
];

pub(super) fn editor_command(
    chat: &ChatSection,
    visual: Option<&str>,
    editor: Option<&str>,
) -> (Vec<String>, Vec<String>) {
    let (configured, config_warning) = chat.editor_setting();
    let (argv, editor_warning) = editor_argv(configured, visual, editor);
    (
        argv,
        config_warning.into_iter().chain(editor_warning).collect(),
    )
}

pub(super) fn open_editor_command(
    chat: &ChatSection,
    visual: Option<&str>,
    editor: Option<&str>,
) -> (Vec<String>, Vec<String>) {
    let (configured, warning) = chat.open_editor_setting();
    if let Some(args) = configured {
        return (args.to_vec(), Vec::new());
    }
    let (argv, warnings) = editor_command(chat, visual, editor);
    (argv, warning.into_iter().chain(warnings).collect())
}

fn path_value(path: &Path) -> Value {
    Value::String(path.display().to_string())
}

fn count_value(count: usize) -> Value {
    Value::Integer(i64::try_from(count).unwrap_or(i64::MAX))
}

pub(super) fn flag_settings(args: &ChatArgs, harness: ChatHarness) -> Vec<Setting> {
    let flag = |name: &'static str, value: Value, key: Option<&'static str>| Setting {
        origin: Origin::Flag(name),
        value,
        key,
    };
    let permission_mode_key = match harness {
        ChatHarness::Agy => "chat.agy.permission_mode",
        ChatHarness::Fx => "chat.permissions",
        ChatHarness::Claude => "chat.claude.permission_mode",
    };
    let skills = Value::Array(args.skills.iter().map(|dir| path_value(dir)).collect());
    [
        args.store
            .as_deref()
            .map(|dir| flag("--store", path_value(dir), None)),
        args.model
            .as_ref()
            .filter(|_| harness == ChatHarness::Fx)
            .map(|model| {
                flag(
                    "--model",
                    Value::String(model.as_str().to_string()),
                    Some("chat.fx.model"),
                )
            }),
        args.name
            .clone()
            .map(|name| flag("--name", Value::String(name), Some("chat.name"))),
        args.recent_history_tokens.map(|tokens| {
            flag(
                "--recent-history-tokens",
                count_value(tokens),
                Some("chat.recent_history_tokens"),
            )
        }),
        args.wrap_width
            .map(|width| flag("--wrap-width", count_value(width), Some("chat.wrap_width"))),
        (!args.skills.is_empty()).then(|| flag("--skill", skills, Some("chat.skills"))),
        args.permission_mode.clone().map(|mode| {
            flag(
                "--permission-mode",
                Value::String(mode),
                Some(permission_mode_key),
            )
        }),
        args.worktree_dir.clone().map(|dir| {
            flag(
                "--worktree-dir",
                Value::String(dir),
                Some("chat.worktree_dir"),
            )
        }),
        args.no_inbox_sound.then(|| {
            flag(
                "--no-inbox-sound",
                Value::Boolean(false),
                Some("chat.inbox_alert_sound"),
            )
        }),
        args.no_inbox_notification.then(|| {
            flag(
                "--no-inbox-notification",
                Value::Boolean(false),
                Some("chat.inbox_alert_notification"),
            )
        }),
        args.skip_summary.then(|| {
            flag(
                "--skip-summary",
                Value::Boolean(false),
                Some("chat.resume_summary"),
            )
        }),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub(super) fn chat_env() -> Vec<Setting> {
    env_settings(&CHAT_ENV, |name| std::env::var(name).ok())
}

pub(super) fn served(settings: Settings, store: &Path) -> ConfigSnapshot {
    let config = &settings.loaded.config;
    let home = dirs::home_dir();
    let prompts = config.chat.prompt_files(home.as_deref());
    let sources = SkillSources {
        cli: &[],
        env: &env_skills(),
        config: &config.chat.skills,
    };
    let file = |path: &Path| FileState::of(absolute_from(path, &settings.cwd));
    ConfigSnapshot {
        usage: file(&usage_path()),
        claude_dir: home
            .as_deref()
            .map(|home| claude_dir(config.claude.config_dir.as_deref(), home)),
        prompt_file: prompts.behaviour.map(FileState::of),
        append_prompts: prompts.appends.into_iter().map(FileState::of).collect(),
        skills: resolve_skills(&sources, home.as_deref())
            .iter()
            .map(|dir| file(dir))
            .collect(),
        warnings: Vec::new(),
        global: FileState::of(settings.global_config),
        store_file: FileState::of(settings.store_config),
        store_dir: store.to_path_buf(),
        env: chat_env(),
        flags: Vec::new(),
        rows: settings.loaded.rows,
        effective: settings.loaded.effective,
    }
}

pub(super) fn print(snapshot: &ConfigSnapshot, out: &mut dyn Write) -> io::Result<()> {
    let now = effective_now(&snapshot.global.path, &snapshot.store_file.path);
    let changed = now != snapshot.effective;
    write!(out, "{}", config_view(&snapshot.rechecked(), changed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn args() -> ChatArgs {
        ChatArgs {
            command: None,
            store: None,
            name: None,
            thread: None,
            new_thread: false,
            earlier: None,
            connect: None,
            prompt: false,
            pair: None,
            output: false,
            follow: None,
            model: None,
            effort: None,
            recent_history_tokens: None,
            wrap_width: None,
            skills: Vec::new(),
            permission_mode: None,
            worktree_dir: None,
            no_inbox_sound: false,
            no_inbox_notification: false,
            skip_summary: false,
        }
    }

    fn setting(name: &'static str, value: Value, key: Option<&'static str>) -> Setting {
        Setting {
            origin: Origin::Flag(name),
            value,
            key,
        }
    }

    #[test]
    fn no_flags_give_no_settings() {
        assert!(flag_settings(&args(), ChatHarness::Claude).is_empty());
        assert!(flag_settings(&args(), ChatHarness::Agy).is_empty());
    }

    #[test]
    fn fx_flag_settings_show_model_and_permission_overrides() {
        let args = ChatArgs {
            model: Some(ralph_core::chat_memory::FxModel::parse("gpt-5").unwrap()),
            permission_mode: Some("ask".into()),
            ..args()
        };
        assert_eq!(
            flag_settings(&args, ChatHarness::Fx),
            [
                ("--model", "gpt-5", "chat.fx.model"),
                ("--permission-mode", "ask", "chat.permissions"),
            ]
            .map(|(name, value, key)| setting(name, value.into(), Some(key)))
        );
    }

    #[test]
    fn permission_mode_flag_targets_the_active_harness_key() {
        let args = ChatArgs {
            permission_mode: Some("accept-edits".into()),
            ..args()
        };
        assert_eq!(
            flag_settings(&args, ChatHarness::Agy),
            [setting(
                "--permission-mode",
                Value::String("accept-edits".into()),
                Some("chat.agy.permission_mode")
            )]
        );
    }

    #[test]
    fn each_given_flag_names_the_key_it_overrides() {
        let args = ChatArgs {
            command: None,
            store: Some(PathBuf::from("rel/store")),
            name: Some("review".into()),
            thread: None,
            new_thread: false,
            earlier: None,
            connect: None,
            prompt: false,
            pair: None,
            output: false,
            follow: None,
            model: None,
            effort: None,
            recent_history_tokens: Some(5000),
            wrap_width: Some(90),
            skills: vec![PathBuf::from("/a"), PathBuf::from("/b")],
            permission_mode: Some("plan".into()),
            worktree_dir: Some(".wt".into()),
            no_inbox_sound: true,
            no_inbox_notification: true,
            skip_summary: true,
        };
        let text = |s: &str| Value::String(s.into());
        assert_eq!(
            flag_settings(&args, ChatHarness::Claude),
            [
                setting("--store", text("rel/store"), None),
                setting("--name", text("review"), Some("chat.name")),
                setting(
                    "--recent-history-tokens",
                    Value::Integer(5000),
                    Some("chat.recent_history_tokens")
                ),
                setting("--wrap-width", Value::Integer(90), Some("chat.wrap_width")),
                setting(
                    "--skill",
                    Value::Array(vec![text("/a"), text("/b")]),
                    Some("chat.skills")
                ),
                setting(
                    "--permission-mode",
                    text("plan"),
                    Some("chat.claude.permission_mode")
                ),
                setting("--worktree-dir", text(".wt"), Some("chat.worktree_dir")),
                setting(
                    "--no-inbox-sound",
                    Value::Boolean(false),
                    Some("chat.inbox_alert_sound")
                ),
                setting(
                    "--no-inbox-notification",
                    Value::Boolean(false),
                    Some("chat.inbox_alert_notification")
                ),
                setting(
                    "--skip-summary",
                    Value::Boolean(false),
                    Some("chat.resume_summary")
                ),
            ]
        );
    }
}
