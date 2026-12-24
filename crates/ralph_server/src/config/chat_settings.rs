use super::empty_submit;
use super::permissions::permission_setting;
use super::{ChatSection, EditorSetting, WORKER_QUIET_SECS};
use ralph_core::chat::{ResetLimits, RESET_TOKENS, RESET_TURNS};
use ralph_core::chat_send_it::{Limits, VerifyMode};
use ralph_core::chat_skills::expand_home;
use ralph_core::chat_status::EmptySubmit;
use ralph_core::worker::PermissionMode;
use std::path::{Path, PathBuf};

fn positive_setting(value: Option<&toml::Value>, key: &str, default: u64) -> (u64, Option<String>) {
    match value.map(toml::Value::as_integer) {
        None => (default, None),
        Some(Some(n)) if n > 0 => (n.unsigned_abs(), None),
        Some(_) => (
            default,
            Some(format!(
                "[chat] {key} must be a positive integer; using {default}"
            )),
        ),
    }
}

pub const SEND_IT_DEFAULT_MAX_USD: f64 = 5.0;
pub const SEND_IT_DEFAULT_MAX_TURNS: u32 = 15;

pub fn clamp_send_it(max_turns: u32, max_usd: f64) -> (Limits, Vec<String>) {
    let mut warnings = Vec::new();
    let max_turns = if max_turns == 0 {
        warnings.push(format!(
            "[chat] send_it_max_turns must be a positive integer; using {SEND_IT_DEFAULT_MAX_TURNS}"
        ));
        SEND_IT_DEFAULT_MAX_TURNS
    } else {
        max_turns
    };
    let max_usd = if max_usd.is_finite() && max_usd > 0.0 {
        max_usd
    } else {
        warnings.push(format!(
            "[chat] send_it_max_usd must be a positive number; using {SEND_IT_DEFAULT_MAX_USD}"
        ));
        SEND_IT_DEFAULT_MAX_USD
    };
    (
        Limits {
            max_turns,
            max_usd,
            verify: VerifyMode::default(),
        },
        warnings,
    )
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct PromptFiles {
    pub behaviour: Option<PathBuf>,
    pub appends: Vec<PathBuf>,
    pub emphasis: bool,
}

impl ChatSection {
    pub fn prompt_files(&self, home: Option<&Path>) -> PromptFiles {
        PromptFiles {
            behaviour: self
                .prompt_file
                .as_deref()
                .map(|path| expand_home(path, home)),
            appends: self
                .append_prompt_files
                .iter()
                .map(|path| expand_home(path, home))
                .collect(),
            emphasis: self.emphasis,
        }
    }

    pub fn permissions_setting(&self) -> (PermissionMode, Option<String>) {
        permission_setting("chat", self.permissions.as_ref())
    }

    pub fn worker_quiet_setting(&self) -> (u64, Option<String>) {
        positive_setting(
            self.worker_quiet_secs.as_ref(),
            "worker_quiet_secs",
            WORKER_QUIET_SECS,
        )
    }

    pub fn reset_limits_setting(&self) -> (ResetLimits, Vec<String>) {
        let (turns, turns_warning) =
            positive_setting(self.reset_turns.as_ref(), "reset_turns", RESET_TURNS);
        let (tokens, tokens_warning) =
            positive_setting(self.reset_tokens.as_ref(), "reset_tokens", RESET_TOKENS);
        (
            ResetLimits { turns, tokens },
            turns_warning.into_iter().chain(tokens_warning).collect(),
        )
    }

    pub fn send_it_setting(&self) -> (Limits, Vec<String>) {
        let (limits, mut warnings) = clamp_send_it(self.send_it_max_turns, self.send_it_max_usd);
        let (verify, warning) = self.send_it_verify_setting();
        warnings.extend(warning);
        (Limits { verify, ..limits }, warnings)
    }

    pub fn send_it_verify_setting(&self) -> (VerifyMode, Option<String>) {
        match self.send_it_verify.as_deref().map(str::parse) {
            None => (VerifyMode::default(), None),
            Some(Ok(mode)) => (mode, None),
            Some(Err(error)) => (
                VerifyMode::default(),
                Some(format!(
                    "[chat] send_it_verify = {error}; using \"observe\""
                )),
            ),
        }
    }

    pub fn empty_submit_setting(&self) -> (EmptySubmit, Option<String>) {
        empty_submit::resolve_empty_submit(
            self.empty_submit.as_deref(),
            self.empty_prompt.as_deref(),
        )
    }

    pub fn editor_setting(&self) -> (Option<&[String]>, Option<String>) {
        match &self.editor {
            Some(EditorSetting::Argv(argv)) => (Some(argv), None),
            Some(EditorSetting::Program(_) | EditorSetting::Invalid(_)) => (
                None,
                Some(
                    "[chat] editor must be a list of strings; using $VISUAL or $EDITOR".to_string(),
                ),
            ),
            None => (None, None),
        }
    }

    pub fn open_editor_setting(&self) -> (Option<&[String]>, Option<String>) {
        let args = match &self.open_editor {
            Some(EditorSetting::Argv(args)) => args.as_slice(),
            Some(EditorSetting::Program(program)) => std::slice::from_ref(program),
            None => return (None, None),
            Some(EditorSetting::Invalid(_)) => &[],
        };
        if args
            .first()
            .is_some_and(|program| !program.trim().is_empty())
            && args.iter().all(|arg| !arg.contains('\0'))
        {
            (Some(args), None)
        } else {
            (
                None,
                Some("[chat] open_editor requires a nonblank program or an argument list without NUL. Falling back to editor, $VISUAL or $EDITOR.".to_string()),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_files_expand_home_and_keep_other_paths() {
        let chat = ChatSection {
            prompt_file: Some(PathBuf::from("~/p.md")),
            append_prompt_files: vec![PathBuf::from("/cfg/a.md"), PathBuf::from("~")],
            ..ChatSection::default()
        };
        assert_eq!(
            chat.prompt_files(Some(Path::new("/h"))),
            PromptFiles {
                behaviour: Some(PathBuf::from("/h/p.md")),
                appends: vec![PathBuf::from("/cfg/a.md"), PathBuf::from("/h")],
                emphasis: false,
            }
        );
        let on = ChatSection {
            emphasis: true,
            ..ChatSection::default()
        };
        assert!(on.prompt_files(None).emphasis);
        assert!(!ChatSection::default().prompt_files(None).emphasis);
        assert_eq!(
            chat.prompt_files(None).behaviour,
            Some(PathBuf::from("~/p.md"))
        );
    }

    #[test]
    fn send_it_values_in_range_pass_through_without_warnings() {
        assert_eq!(
            clamp_send_it(1, 0.01),
            (
                Limits {
                    max_turns: 1,
                    max_usd: 0.01,
                    verify: VerifyMode::Observe
                },
                Vec::new()
            )
        );
        let (settings, warnings) = ChatSection::default().send_it_setting();
        assert_eq!(
            settings,
            Limits {
                max_turns: 15,
                max_usd: 5.0,
                verify: VerifyMode::Observe
            }
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn send_it_bad_max_usd_resets_to_five() {
        for usd in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let (settings, warnings) = clamp_send_it(15, usd);
            assert_eq!(settings.max_usd, 5.0, "{usd}");
            assert_eq!(warnings.len(), 1);
            assert!(warnings[0].contains("send_it_max_usd"));
        }
    }

    #[test]
    fn send_it_zero_max_turns_resets_to_fifteen() {
        let (settings, warnings) = clamp_send_it(0, 5.0);
        assert_eq!(settings.max_turns, 15);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("send_it_max_turns"));
    }

    #[test]
    fn send_it_verify_defaults_to_observe_without_a_warning() {
        assert_eq!(
            ChatSection::default().send_it_verify_setting(),
            (VerifyMode::Observe, None)
        );
    }

    #[test]
    fn send_it_verify_reads_each_mode() {
        for (text, mode) in [
            ("off", VerifyMode::Off),
            ("observe", VerifyMode::Observe),
            ("enforce", VerifyMode::Enforce),
        ] {
            let section = ChatSection {
                send_it_verify: Some(text.to_string()),
                ..ChatSection::default()
            };
            assert_eq!(section.send_it_verify_setting(), (mode, None));
        }
    }

    #[test]
    fn send_it_verify_bad_value_warns_and_uses_observe() {
        let section = ChatSection {
            send_it_verify: Some("strict".to_string()),
            ..ChatSection::default()
        };
        let (mode, warning) = section.send_it_verify_setting();
        assert_eq!(mode, VerifyMode::Observe);
        let warning = warning.unwrap();
        assert!(warning.starts_with("[chat] send_it_verify"), "{warning}");
        assert!(warning.contains("\"strict\""), "{warning}");
    }

    #[test]
    fn send_it_setting_carries_the_verify_mode() {
        for (text, mode) in [
            ("off", VerifyMode::Off),
            ("observe", VerifyMode::Observe),
            ("enforce", VerifyMode::Enforce),
        ] {
            let section = ChatSection {
                send_it_verify: Some(text.to_string()),
                ..ChatSection::default()
            };
            let (limits, warnings) = section.send_it_setting();
            assert_eq!(limits.verify, mode);
            assert!(warnings.is_empty());
        }
    }

    #[test]
    fn send_it_setting_warns_about_a_bad_verify_value_and_uses_observe() {
        let section = ChatSection {
            send_it_verify: Some("strict".to_string()),
            ..ChatSection::default()
        };
        let (limits, warnings) = section.send_it_setting();
        assert_eq!(limits.verify, VerifyMode::Observe);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("send_it_verify"));
    }

    #[test]
    fn send_it_each_bad_key_warns_separately() {
        let (settings, warnings) = clamp_send_it(0, 0.0);
        assert_eq!(
            settings,
            Limits {
                max_turns: 15,
                max_usd: 5.0,
                verify: VerifyMode::Observe
            }
        );
        assert_eq!(warnings.len(), 2);
    }

    #[test]
    fn chat_permissions_parse_default_to_ask_and_warn_on_wrong_values() {
        let parse = |text: &str| {
            toml::from_str::<crate::config::AppConfig>(text)
                .unwrap()
                .chat
                .permissions_setting()
        };
        assert_eq!(
            parse("[chat]\npermissions = \"yolo\"\n"),
            (PermissionMode::Yolo, None)
        );
        assert_eq!(parse(""), (PermissionMode::Ask, None));
        let (mode, warning) = parse("[chat]\npermissions = \"auto\"\n");
        assert_eq!(mode, PermissionMode::Ask);
        assert!(warning.unwrap().starts_with("[chat]"));
    }
}
