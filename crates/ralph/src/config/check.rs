use super::{MermaidStyleExt, ThemeWarnings};
use ralph_core::chat::resolve_watch_timeout;
use ralph_core::chat_cell::resolve_cell_limits;
use ralph_core::chat_edit_mode::resolve_edit_mode;
use ralph_core::chat_view::{resolve_view_pager, resolve_view_target};
use ralph_core::claude_leftovers::configured_dir;
use ralph_server::config::{ignored_extras, memory_pass_notes, AppConfig, ConfigError, RetiredKey};
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct CheckReport {
    pub errors: Vec<String>,
    pub notes: Vec<String>,
}

pub fn hard_errors(config: &AppConfig) -> Vec<String> {
    let chat = &config.chat;
    resolve_watch_timeout(chat.watch_timeout_secs)
        .err()
        .into_iter()
        .chain(
            resolve_cell_limits(None, None, chat.cell_output_limit, chat.cell_output_bytes).err(),
        )
        .chain(config.schedule.errors())
        .collect()
}

pub fn missing_config_dir(
    config: &AppConfig,
    home: Option<&Path>,
    exists: impl Fn(&Path) -> bool,
) -> Option<String> {
    let dir = configured_dir(config.claude.config_dir.as_deref(), home)?;
    (!exists(&dir)).then(|| format!("[claude] config_dir {} does not exist", dir.display()))
}

pub fn check(content: &str, path: &str) -> Result<CheckReport, ConfigError> {
    let (mut report, config) = check_layer(content, path)?;
    if let Err(error) = config.check_tour() {
        report.errors.push(error.to_string());
    }
    Ok(report)
}

pub(super) fn check_layer(
    content: &str,
    path: &str,
) -> Result<(CheckReport, AppConfig), ConfigError> {
    let (config, unknown) = AppConfig::parse_reporting_unknown(content, path)?;
    let chat = &config.chat;
    let (retired, unknown): (Vec<String>, Vec<String>) = unknown
        .into_iter()
        .partition(|key| matches!(RetiredKey::parse(key), Some(RetiredKey::AskSection)));
    let retired: BTreeSet<RetiredKey> = retired
        .iter()
        .filter_map(|key| RetiredKey::parse(key))
        .collect();
    let (view_target, view_warning) = resolve_view_target(chat.view.as_deref());
    let errors = unknown
        .into_iter()
        .map(|key| format!("unknown key: {key}"))
        .chain(config.theme.warnings())
        .chain(config.changes.warnings())
        .chain(config.mermaid.style.warnings())
        .chain(chat.permissions_setting().1)
        .chain(
            [
                config
                    .chat_permission_mode(None, None)
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
                config
                    .chat_agy_permission_mode(None, None)
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
            ]
            .into_iter()
            .filter_map(Result::err),
        )
        .chain(chat.worker_quiet_setting().1)
        .chain(chat.reset_limits_setting().1)
        .chain(chat.send_it_setting().1)
        .chain(chat.empty_submit_setting().1)
        .chain(chat.editor_setting().1)
        .chain(chat.open_editor_setting().1)
        .chain(resolve_edit_mode(chat.edit_mode.as_deref()).1)
        .chain(resolve_view_pager(chat.view_pager.as_deref(), view_target).1)
        .chain(view_warning)
        .chain(config.workers.shell_setting().1)
        .chain(config.agy.permissions_setting().1)
        .chain(config.opencode.permissions_setting().1)
        .chain(config.agy.selection_errors())
        .chain(hard_errors(&config))
        .collect();
    let report = CheckReport {
        errors,
        notes: retired
            .iter()
            .map(RetiredKey::to_string)
            .chain(config.theme.deprecations())
            .chain(
                ignored_extras(&config, chat.harness)
                    .into_iter()
                    .map(|extra| format!("chat.harness agy ignores {extra}")),
            )
            .chain(memory_pass_notes(&config))
            .collect(),
    };
    Ok((report, config))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thinking_defaults_merges_and_rejects_typos() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let global = dir.path().join("global.toml");
        let store = dir.path().join("store.toml");
        let default = toml::Value::try_from(AppConfig::new())?;
        assert_eq!(default["chat"]["thinking"].as_str(), Some("preview"));
        std::fs::write(&global, "[chat]\nthinking = \"off\"\n")?;
        std::fs::write(&store, "[chat]\nthinking = \"full\"\n")?;
        let merged = toml::Value::try_from(AppConfig::load_layers(&global, Some(&store))?)?;
        assert_eq!(merged["chat"]["thinking"].as_str(), Some("full"));
        for value in ["off", "preview", "full"] {
            let report = check(&format!("[chat]\nthinking = \"{value}\"\n"), "c")?;
            assert!(report.errors.is_empty(), "{report:?}");
        }
        assert!(check("[chat]\nthinking = \"previe\"\n", "c").is_err());
        assert!(check("[chat]\nthinking = true\n", "c").is_err());
        std::fs::write(&store, "[chat]\nthinking = \"previe\"\n")?;
        let err = AppConfig::load_layers(&global, Some(&store)).unwrap_err();
        assert!(err.to_string().contains("store.toml"), "{err}");
        Ok(())
    }

    fn errors(content: &str) -> Vec<String> {
        check(content, "config.toml").unwrap().errors
    }

    #[test]
    fn config_check_reports_the_same_errors_as_tour() {
        let cases = [
            "harness = 'codxe'",
            "harness = 'opencode'",
            "provider = 'google'",
            "effort = 'low'",
            "harness = 1",
            "model = false",
            "provider = []",
            "effort = 2",
            "model = '--option'",
            "harness = 'fx'\nmodel = 'two words'",
            "harness = 'fx'\nprovider = '--option'",
            "harness = 'fx'\neffort = 'two words'",
        ];
        let configs = cases.map(|setting| format!("[chat]\nharness = 'claude'\n[tour]\n{setting}"));
        let expected = configs.each_ref().map(|text| {
            let (config, _) = AppConfig::parse_reporting_unknown(text, "config.toml").unwrap();
            vec![config.tour_selection().err().unwrap().to_string()]
        });
        assert_eq!(configs.each_ref().map(|text| errors(text)), expected);
    }

    #[test]
    fn config_check_uses_the_chat_harness_for_tour_effort() {
        assert_eq!(
            errors("[chat]\nharness = 'fx'\n[tour]\neffort = 'two words'"),
            ["tour.effort must not contain whitespace"]
        );
    }

    #[test]
    fn guard_config_check_skips_tour_without_settings() {
        for section in ["", "[tour]"] {
            let text =
                format!("[chat]\nharness = 'claude'\n[claude]\nmodel = '--option'\n{section}");
            let (config, _) = AppConfig::parse_reporting_unknown(&text, "config.toml").unwrap();
            assert!(config
                .tour_selection()
                .is_err_and(|error| error.to_string().starts_with("tour.model ")));
            assert!(errors(&text).iter().all(|error| !error.contains("tour.")));
        }
    }

    #[test]
    fn guard_tour_unknown_keys_do_not_trigger_inherited_model_errors() {
        assert_eq!(
            errors("[claude]\nmodel = '--option'\n[tour]\nunknown = 1"),
            ["unknown key: tour.unknown"]
        );
    }

    #[test]
    fn prompt_prefixes_default_to_false_and_accept_a_store_override() {
        let dir = tempfile::tempdir().unwrap();
        let global = dir.path().join("global.toml");
        let store = dir.path().join("store.toml");
        std::fs::write(&global, "[chat]\nprompt_prefixes = false\n").unwrap();
        std::fs::write(&store, "[chat]\nprompt_prefixes = true\n").unwrap();
        let default = toml::Value::try_from(AppConfig::new()).unwrap();
        assert_eq!(
            default["chat"].get("prompt_prefixes"),
            Some(&toml::Value::Boolean(false))
        );
        let merged =
            toml::Value::try_from(AppConfig::load_layers(&global, Some(&store)).unwrap()).unwrap();
        assert_eq!(
            merged["chat"].get("prompt_prefixes"),
            Some(&toml::Value::Boolean(true))
        );
    }

    #[test]
    fn a_string_is_an_invalid_prefix_setting() {
        let error = check("[chat]\nprompt_prefixes = \"true\"\n", "c")
            .unwrap_err()
            .to_string();
        assert!(error.contains("boolean"), "{error}");
    }

    #[test]
    fn valid_file_has_no_errors() {
        assert_eq!(
            check("[chat]\nedit_mode = \"vi\"\n", "c").unwrap(),
            CheckReport::default()
        );
    }

    #[test]
    fn web_section_is_validated() {
        assert!(check("[web]\nansi_dark = [\"#000\"]\n", "c").is_err());
        assert!(check("[web]\nfont = \"Geist Mono, monospace\"\n", "c")
            .unwrap()
            .errors
            .is_empty());
    }

    #[test]
    fn workers_shell_accepts_none_and_rejects_unknown() {
        assert_eq!(
            errors("[workers]\nshell = \"fish\"\n"),
            ["[workers] shell must be \"zsh\", \"bash\", or \"none\""]
        );
        assert!(errors("[workers]\nshell = \"none\"\n").is_empty());
    }

    #[test]
    fn web_port_is_validated() {
        assert!(check("[web]\nport = 65536\n", "c").is_err());
        assert!(check("[web]\nport = 8080\n", "c")
            .unwrap()
            .errors
            .is_empty());
    }

    #[test]
    fn config_check_rejects_claude_shell_as_an_unknown_key() {
        for value in ["bash", "zsh", "fish"] {
            assert_eq!(
                errors(&format!("[claude]\nshell = \"{value}\"\n")),
                ["unknown key: claude.shell"]
            );
        }
    }

    #[test]
    fn missing_config_dir_is_reported_after_home_expansion() {
        let config = AppConfig::parse_reporting_unknown("[claude]\nconfig_dir = \"~/alt\"\n", "c")
            .unwrap()
            .0;
        let home = Some(Path::new("/h"));
        assert_eq!(
            missing_config_dir(&config, home, |_| false),
            Some("[claude] config_dir /h/alt does not exist".to_string())
        );
        assert_eq!(
            missing_config_dir(&config, home, |dir| dir == Path::new("/h/alt")),
            None
        );
        assert_eq!(missing_config_dir(&AppConfig::new(), home, |_| false), None);
    }

    #[test]
    fn bad_toml_and_invalid_workers_fail() {
        assert!(check("[chat", "c").is_err());
        assert!(check("[workers]\nview = \"grid\"\n", "c").is_err());
    }

    #[test]
    fn unknown_keys_report_dotted_paths() {
        assert_eq!(
            errors("[chat]\nwrap_widh = 80\n"),
            ["unknown key: chat.wrap_widh"]
        );
        assert_eq!(
            errors("[wire.prices]\n[workers.x]\ny = 1\n"),
            ["unknown key: workers.x"]
        );
    }

    #[test]
    fn config_check_reports_an_empty_view_pager() {
        assert!(errors("[chat]\nview_pager = \"none\"\n").is_empty());
        let reported = errors("[chat]\nview_pager = \" \"\n");
        assert_eq!(reported.len(), 1, "{reported:?}");
        assert!(reported[0].contains("view_pager"), "{reported:?}");
        assert!(reported[0].contains("\"less -r\""), "{reported:?}");
        let rex_reported = errors("[chat]\nview = \"rex-pane\"\nview_pager = \" \"\n");
        assert_eq!(rex_reported.len(), 1, "{rex_reported:?}");
        assert!(rex_reported[0].contains("\"none\""), "{rex_reported:?}");
    }

    #[test]
    fn config_check_reports_an_unknown_view_value() {
        assert!(errors("[chat]\nview = \"rex-pane\"\n").is_empty());
        assert!(errors("[chat]\nview = \"rex-float\"\n").is_empty());
        let reported = errors("[chat]\nview = \"tab\"\n");
        assert_eq!(reported.len(), 1, "{reported:?}");
        assert!(reported[0].contains("\"tab\""), "{reported:?}");
    }

    #[test]
    fn warning_only_values_are_errors() {
        assert_eq!(errors("[chat]\nedit_mode = \"nano\"\n").len(), 1);
        assert_eq!(errors("[theme.agent]\nbad = \"x\"\n").len(), 1);
    }

    #[test]
    fn a_bad_send_it_verify_is_an_error_and_a_good_one_is_not() {
        let bad = errors("[chat]\nsend_it_verify = \"strict\"\n");
        assert_eq!(bad.len(), 1, "{bad:?}");
        assert!(bad[0].contains("send_it_verify"), "{bad:?}");
        for mode in ["off", "observe", "enforce"] {
            assert!(errors(&format!("[chat]\nsend_it_verify = \"{mode}\"\n")).is_empty());
        }
    }

    #[test]
    fn mermaid_style_values_are_checked_and_its_config_is_free_form() {
        assert_eq!(
            errors("[mermaid.style]\nfont_size = 0.0\n"),
            ["[mermaid.style] font_size = 0 is not above 0; using 16"]
        );
        assert!(errors("[mermaid.style.config.flowchart]\nnodeSpacing = 30\n").is_empty());
    }

    #[test]
    fn config_check_accepts_cursor_and_opencode_as_schedule_harness() {
        for harness in ["cursor", "opencode"] {
            let content = format!("[schedule]\nharness = \"{harness}\"");
            assert_eq!(errors(&content), [""; 0], "{harness}");
        }
    }

    #[test]
    fn config_check_accepts_a_supported_schedule_harness_and_model() {
        let content = "[schedule]\nharness = \"codex\"\nmodel = \"m\"";
        assert_eq!(errors(content), [""; 0]);
    }

    #[test]
    fn a_schedule_model_with_a_space_is_rejected() {
        for model in ["", "a b"] {
            assert_eq!(
                errors(&format!("[schedule]\nmodel = \"{model}\"")),
                ["[schedule] model must be non-empty with no whitespace"]
            );
        }
    }

    #[test]
    fn zero_watch_timeout_is_an_error() {
        assert_eq!(
            errors("[chat]\nwatch_timeout_secs = 0\n"),
            ["watch_timeout_secs must be above 0."]
        );
    }

    #[test]
    fn an_agy_chat_reports_only_claude_only_ignored_extras_as_notes() {
        let agy = "[chat]\nharness = 'agy'\n[chat.agy]\nmodel = 'gemini-3-flash'\n";
        let report = check(agy, "c").unwrap();
        assert!(report.errors.is_empty());
        assert!(report.notes.is_empty());
        let with_claude_only =
            "[chat]\nharness = 'agy'\nuser_settings = true\n[claude]\nconfig_dir = '/c'\n";
        let report = check(with_claude_only, "c").unwrap();
        assert!(report.errors.is_empty());
        assert_eq!(report.notes.len(), 2);
        assert!(check("", "c").unwrap().notes.is_empty());
    }

    #[test]
    fn a_memory_harness_without_a_slot_is_a_config_check_note() {
        let report = check("[tag]\nharness = 'opencode'\n", "c").unwrap();
        assert!(report.errors.is_empty());
        assert_eq!(
            report.notes,
            ["tag.harness opencode has no one-shot pass; tagging is off"]
        );
    }

    #[test]
    fn config_check_notes_ignored_provider_and_stays_quiet_for_fx() {
        let fx = check(
            "[nap]\nharness = 'fx'\nprovider = 'google'\nmodel = 'gemini-4-hydrogen'\neffort = 'low'\n\
             [tag]\nharness = 'fx'\nprovider = 'google'\neffort = 'low'\n",
            "c",
        )
        .unwrap();
        assert!(fx.errors.is_empty() && fx.notes.is_empty(), "{fx:?}");
        let claude = check(
            "[nap]\nharness = 'claude'\nprovider = 'google'\neffort = 'low'\n",
            "c",
        )
        .unwrap();
        assert!(claude.errors.is_empty());
        assert_eq!(claude.notes.len(), 2, "{:?}", claude.notes);
        assert!(claude.notes.iter().any(|n| n.contains("nap.provider")));
        assert!(claude.notes.iter().any(|n| n.contains("nap.effort")));
    }

    #[test]
    fn legacy_agent_is_a_note_only() {
        let report = check("[theme]\nagent = \"x\"\n", "c").unwrap();
        assert!(report.errors.is_empty());
        assert_eq!(report.notes.len(), 1);
    }

    #[test]
    fn a_non_bool_emphasis_is_an_error_and_a_bool_is_not() {
        assert!(check("[chat]\nemphasis = \"yes\"\n", "c").is_err());
        assert!(errors("[chat]\nemphasis = true\n").is_empty());
    }

    #[test]
    fn non_bool_pill_style_keys_are_errors_and_bools_are_not() {
        assert!(check("[chat]\nemphasis_round = \"yes\"\n", "c").is_err());
        assert!(check("[chat]\nemphasis_icons = \"yes\"\n", "c").is_err());
        assert!(errors("[chat]\nemphasis_round = true\n").is_empty());
        assert!(errors("[chat]\nemphasis_icons = true\n").is_empty());
    }

    #[test]
    fn a_bad_claude_permission_mode_is_an_error_for_chat() {
        let bad = errors("[chat.claude]\npermission_mode = \"yolo\"\n");
        assert_eq!(bad.len(), 1, "{bad:?}");
        assert!(
            bad[0].starts_with("chat.claude.permission_mode: "),
            "{bad:?}"
        );
        assert!(errors("[chat.claude]\npermission_mode = \"plan\"\n").is_empty());
    }

    #[test]
    fn an_old_ask_section_is_one_no_longer_used_note() {
        let old = "[ask]\npermissions = \"yolo\"\n[ask.claude]\npermission_mode = \"plan\"\n";
        assert_eq!(
            check(old, "c").unwrap(),
            CheckReport {
                errors: Vec::new(),
                notes: vec!["[ask] is no longer used; remove it".to_string()],
            }
        );
    }

    #[test]
    fn an_old_ask_path_theme_key_is_a_note_not_an_error() {
        assert_eq!(
            check("[theme.ui]\nask_path = \"red\"\n", "c").unwrap(),
            CheckReport {
                errors: Vec::new(),
                notes: vec!["[theme.ui] ask_path is no longer used; remove it".to_string()],
            }
        );
    }

    #[test]
    fn an_unknown_section_near_ask_is_still_an_error() {
        assert_eq!(errors("[asks]\nx = 1\n"), ["unknown key: asks"]);
    }

    #[test]
    fn a_removed_permission_mode_key_fails_and_names_the_claude_table() {
        let message = check("[chat]\npermission_mode = \"plan\"\n", "c")
            .unwrap_err()
            .to_string();
        assert!(message.contains("[chat.claude]"), "{message}");
    }

    #[test]
    fn agy_permissions_are_validated() {
        let valid = check("[agy]\npermissions = \"ask\"\n", "c");
        assert!(matches!(valid, Ok(report) if report.errors.is_empty()));
        let invalid = check("[agy]\npermissions = \"always\"\n", "c");
        assert!(
            matches!(invalid, Ok(report) if report.errors.iter().any(|error| error.contains("[agy] permissions")))
        );
    }

    #[test]
    fn a_bad_agy_chat_permission_mode_is_an_error_and_valid_modes_pass() {
        let bad = errors("[chat.agy]\npermission_mode = \"yolo\"\n");
        assert_eq!(bad.len(), 1, "{bad:?}");
        assert!(bad[0].starts_with("chat.agy.permission_mode: "), "{bad:?}");
        for mode in ["default", "accept-edits", "auto", "plan"] {
            let good = format!("[chat.agy]\npermission_mode = \"{mode}\"\n");
            assert!(errors(&good).is_empty(), "{mode}");
        }
    }

    #[test]
    fn chat_capabilities_accept_bools_and_reject_bad_types_and_unknown_keys() {
        assert!(errors("[chat.capabilities]\nworkers = false\nspec_ui = true\n").is_empty());
        assert!(check("[chat.capabilities]\nspec_ui = \"yes\"\n", "c").is_err());
        assert_eq!(
            errors("[chat.capabilities]\nworker = false\n"),
            ["unknown key: chat.capabilities.worker"]
        );
    }
    #[test]
    fn open_editor_config_check_accepts_valid_and_reports_invalid() {
        for value in ["\"nvim\"", "[\"code\", \"--wait\"]"] {
            let content = format!("[chat]\nopen_editor = {value}\n");
            assert!(
                errors(&content).is_empty(),
                "{value}: {:?}",
                errors(&content)
            );
        }
        assert!(errors("[chat]\n").is_empty());
        for value in [
            "true",
            "[\"nvim\", 1]",
            "\"  \"",
            "[\" \"]",
            "[]",
            "\"bad\\u0000name\"",
        ] {
            let content = format!("[chat]\nopen_editor = {value}\n");
            let reported = errors(&content);
            assert!(
                reported.iter().any(|error| error.contains("open_editor")),
                "{value}: {reported:?}"
            );
        }
    }
}
