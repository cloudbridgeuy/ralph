use super::{AppConfig, ChatSection};
use ralph_core::chat_backend::{harness_model, memory_slot, MemoryHarness, MemorySlot};
use ralph_core::chat_memory::{FxEffort, FxModel, FxProvider, FxSelection, FxTokenError};
use ralph_core::chat_thread_model::{build_model_args, is_claude_model, is_gemini_model};
use ralph_core::worker::PermissionMode;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatClaudeSection {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatAgySection {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatHarness {
    #[default]
    Claude,
    Agy,
    Fx,
}

impl ChatHarness {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Agy => "agy",
            Self::Fx => "fx",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FxChat {
    #[serde(
        serialize_with = "serialize_provider",
        deserialize_with = "deserialize_provider"
    )]
    pub provider: FxProvider,
    #[serde(
        serialize_with = "serialize_model",
        deserialize_with = "deserialize_model"
    )]
    pub model: FxModel,
    #[serde(
        serialize_with = "serialize_effort",
        deserialize_with = "deserialize_effort"
    )]
    pub effort: FxEffort,
}

macro_rules! token_serde {
    ($serialize:ident, $deserialize:ident, $ty:ty) => {
        fn $serialize<S: serde::Serializer>(value: &$ty, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.serialize_str(value.as_str())
        }
        fn $deserialize<'de, D: serde::Deserializer<'de>>(
            deserializer: D,
        ) -> Result<$ty, D::Error> {
            let value = String::deserialize(deserializer)?;
            <$ty>::parse(&value).map_err(serde::de::Error::custom)
        }
    };
}
token_serde!(serialize_provider, deserialize_provider, FxProvider);
token_serde!(serialize_model, deserialize_model, FxModel);
token_serde!(serialize_effort, deserialize_effort, FxEffort);

impl Default for FxChat {
    fn default() -> Self {
        Self {
            provider: FxProvider::parse("google")
                .unwrap_or_else(|_| unreachable!("invalid fx default")),
            model: FxModel::parse("gemini-4-hydrogen")
                .unwrap_or_else(|_| unreachable!("invalid fx default")),
            effort: FxEffort::parse("low").unwrap_or_else(|_| unreachable!("invalid fx default")),
        }
    }
}

impl FxChat {
    pub fn with_model(self, model: FxModel) -> Self {
        Self { model, ..self }
    }

    pub fn with_effort(self, effort: FxEffort) -> Self {
        Self { effort, ..self }
    }
}

pub fn resolve_chat_effort(
    chat: &ChatSection,
    effort: Option<&FxEffort>,
) -> Result<FxChat, String> {
    let Some(effort) = effort else {
        return Ok(chat.fx.clone());
    };
    if chat.harness != ChatHarness::Fx {
        return Err(format!(
            "--effort {} is only supported when chat.harness is fx; chat.harness is {}",
            effort.as_str(),
            chat.harness.as_str()
        ));
    }
    Ok(chat.fx.clone().with_effort(effort.clone()))
}

const MODEL_REQUIREMENT: &str = "must be nonempty and must not start with an option";

fn invalid_model(model: &str) -> bool {
    model.trim().is_empty()
        || model.trim_start().starts_with('-')
        || model.chars().any(char::is_control)
}

fn model_error(name: &str, model: &str) -> Option<String> {
    invalid_model(model).then(|| format!("{name} {MODEL_REQUIREMENT}"))
}

pub fn harness_error(chat: &ChatSection) -> Option<String> {
    let claude = chat
        .claude
        .model
        .as_deref()
        .and_then(|model| model_error("chat.claude.model", model));
    if claude.is_some() || chat.harness != ChatHarness::Agy {
        return claude;
    }
    let agy_model = chat.agy.model.as_deref().and_then(|model| {
        model_error("chat.agy.model", model).or_else(|| {
            is_claude_model(model)
                .then(|| "chat.agy.model must be set to a Gemini model".to_string())
        })
    });
    agy_model.or_else(|| {
        chat.agy
            .effort
            .as_deref()
            .filter(|effort| effort.is_empty() || effort.chars().any(char::is_whitespace))
            .map(|_| "chat.agy.effort must be non-empty with no whitespace".to_string())
    })
}

pub fn claude_model_args(chat: &ChatSection, model_args: Vec<String>) -> Vec<String> {
    if model_args.is_empty() {
        build_model_args(chat.claude.model.as_deref())
    } else {
        model_args
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatModel {
    Claude(Vec<String>),
    Fx(FxChat),
    Agy {
        model: Option<String>,
        effort: Option<String>,
    },
}

fn cli_model(model_args: &[String]) -> Option<&str> {
    model_args
        .windows(2)
        .find(|pair| pair[0] == "--model")
        .map(|pair| pair[1].as_str())
}

pub fn resolve_chat_model(
    chat: &ChatSection,
    model_args: Vec<String>,
) -> Result<ChatModel, String> {
    match chat.harness {
        ChatHarness::Fx => {
            let selection = match cli_model(&model_args) {
                Some(model) => chat
                    .fx
                    .clone()
                    .with_model(FxModel::parse(model).map_err(|e| format!("--model {e}"))?),
                None => chat.fx.clone(),
            };
            Ok(ChatModel::Fx(selection))
        }
        ChatHarness::Claude => {
            if let Some(model) = cli_model(&model_args).filter(|model| is_gemini_model(model)) {
                return Err(format!("--model {model} is a Gemini model; chat.harness is claude, so use a Claude model"));
            }
            if let Some(model) = cli_model(&model_args).filter(|model| !is_claude_model(model)) {
                return Err(format!(
                    "--model {model} is not a Claude model; chat.harness is claude"
                ));
            }
            Ok(ChatModel::Claude(claude_model_args(chat, model_args)))
        }
        ChatHarness::Agy => {
            let model = match cli_model(&model_args) {
                Some(model) if is_claude_model(model) => {
                    return Err(format!(
                    "--model {model} is a claude model; chat.harness is agy, so use a Gemini model"
                ))
                }
                Some(model) if !is_gemini_model(model) => {
                    return Err(format!(
                        "--model {model} is not a Gemini model; chat.harness is agy"
                    ));
                }
                Some(model) => Some(model.to_string()),
                None => chat.agy.model.clone(),
            };
            Ok(ChatModel::Agy {
                model,
                effort: chat.agy.effort.clone(),
            })
        }
    }
}

pub fn ignored_extras(config: &AppConfig, harness: ChatHarness) -> Vec<String> {
    match harness {
        ChatHarness::Claude | ChatHarness::Fx => return Vec::new(),
        ChatHarness::Agy => {}
    }
    let chat = &config.chat;
    [
        (chat.user_settings, "chat.user_settings: not read by agy"),
        (
            config.claude.config_dir.is_some(),
            "claude.config_dir: no claude config isolation on agy",
        ),
        (
            chat.permissions_setting().0 == PermissionMode::Yolo
                && chat.agy.permission_mode.is_some(),
            "chat.agy.permission_mode: skipped while chat.permissions = \"yolo\"",
        ),
    ]
    .into_iter()
    .filter(|(set, _)| *set)
    .map(|(_, note)| note.to_string())
    .collect()
}

fn parse_fx_selection(
    name: &str,
    model: &str,
    provider: Option<&str>,
    effort: Option<&str>,
) -> Result<FxSelection, String> {
    let provider = provider
        .map(|raw| FxProvider::parse(raw).map_err(|err| format!("{name}.provider {err}")))
        .transpose()?;
    let model = harness_model(MemoryHarness::Fx, model)
        .map(|raw| FxModel::parse(raw).map_err(|err| format!("{name}.model {err}")))
        .transpose()?;
    let effort = effort
        .map(|raw| FxEffort::parse(raw).map_err(|err| format!("{name}.effort {err}")))
        .transpose()?;
    Ok(FxSelection {
        provider,
        model,
        effort,
    })
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TourOverrides {
    harness: Option<toml::Value>,
    model: Option<toml::Value>,
    provider: Option<toml::Value>,
    effort: Option<toml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(from = "TourOverrides")]
pub enum TourSection {
    #[default]
    Inherit,
    Custom(TourOverrides),
}

impl From<TourOverrides> for TourSection {
    fn from(values: TourOverrides) -> Self {
        if values == TourOverrides::default() {
            Self::Inherit
        } else {
            Self::Custom(values)
        }
    }
}

impl Serialize for TourSection {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Inherit => TourOverrides::default().serialize(serializer),
            Self::Custom(values) => values.serialize(serializer),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum TourField {
    Harness,
    Model,
    Provider,
    Effort,
}

impl std::fmt::Display for TourField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Harness => "harness",
            Self::Model => "model",
            Self::Provider => "provider",
            Self::Effort => "effort",
        })
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum TourConfigError {
    #[error("tour.{0} must be a string")]
    WrongType(TourField),
    #[error("unknown tour.harness {0:?}; use {names}", names = MemoryHarness::NAMES)]
    UnknownHarness(String),
    #[error("{0} cannot write tours yet")]
    UnsupportedHarness(String),
    #[error("tour.provider and tour.effort require tour.harness = fx")]
    RequiresFx,
    #[error("tour.model {}", MODEL_REQUIREMENT)]
    InvalidModel,
    #[error("tour.model {0}")]
    FxModel(FxTokenError),
    #[error("tour.provider {0}")]
    FxProvider(FxTokenError),
    #[error("tour.effort {0}")]
    FxEffort(FxTokenError),
}

pub struct TourSelection {
    pub harness: MemoryHarness,
    pub model: Option<String>,
    pub fx: FxSelection,
}

impl TourOverrides {
    fn value(&self, field: TourField) -> Result<Option<&str>, TourConfigError> {
        let raw = match field {
            TourField::Harness => &self.harness,
            TourField::Model => &self.model,
            TourField::Provider => &self.provider,
            TourField::Effort => &self.effort,
        };
        raw.as_ref()
            .map(|value| value.as_str().ok_or(TourConfigError::WrongType(field)))
            .transpose()
    }
}

impl AppConfig {
    pub fn check_tour(&self) -> Result<(), TourConfigError> {
        match self.tour {
            TourSection::Inherit => Ok(()),
            TourSection::Custom(_) => self.tour_selection().map(|_| ()),
        }
    }

    pub fn tour_selection(&self) -> Result<TourSelection, TourConfigError> {
        let tour = match &self.tour {
            TourSection::Inherit => &TourOverrides::default(),
            TourSection::Custom(values) => values,
        };
        let name = tour
            .value(TourField::Harness)?
            .unwrap_or(self.chat.harness.as_str());
        let harness = match memory_slot(name) {
            MemorySlot::Ready(harness) => harness,
            MemorySlot::NoSlot => return Err(TourConfigError::UnsupportedHarness(name.to_owned())),
            MemorySlot::Unknown => return Err(TourConfigError::UnknownHarness(name.to_owned())),
        };
        let model = tour.value(TourField::Model)?;
        let provider = tour.value(TourField::Provider)?;
        let effort = tour.value(TourField::Effort)?;
        if harness != MemoryHarness::Fx && (provider.is_some() || effort.is_some()) {
            return Err(TourConfigError::RequiresFx);
        }
        let inherited = match harness {
            MemoryHarness::Claude => self
                .chat
                .claude
                .model
                .as_deref()
                .or(self.claude.model.as_deref()),
            MemoryHarness::Agy => self.chat.agy.model.as_deref().or(self.agy.model.as_deref()),
            MemoryHarness::Codex => self.codex.model.as_deref(),
            MemoryHarness::Cursor => self.cursor.model.as_deref(),
            MemoryHarness::Fx => Some(self.chat.fx.model.as_str()),
        };
        let model = model.or(inherited);
        if model.is_some_and(invalid_model) {
            return Err(TourConfigError::InvalidModel);
        }
        let fx = if harness == MemoryHarness::Fx {
            FxSelection {
                provider: Some(
                    FxProvider::parse(provider.unwrap_or(self.chat.fx.provider.as_str()))
                        .map_err(TourConfigError::FxProvider)?,
                ),
                model: model
                    .map(FxModel::parse)
                    .transpose()
                    .map_err(TourConfigError::FxModel)?,
                effort: Some(
                    FxEffort::parse(effort.unwrap_or(self.chat.fx.effort.as_str()))
                        .map_err(TourConfigError::FxEffort)?,
                ),
            }
        } else {
            FxSelection::default()
        };
        Ok(TourSelection {
            harness,
            model: model.map(str::to_string),
            fx,
        })
    }

    pub fn nap_harness(&self) -> &str {
        self.nap
            .harness
            .as_deref()
            .unwrap_or(self.chat.harness.as_str())
    }

    pub fn tag_harness(&self) -> &str {
        self.tag
            .harness
            .as_deref()
            .unwrap_or(self.chat.harness.as_str())
    }

    pub fn fx_nap_selection(&self) -> Result<FxSelection, String> {
        parse_fx_selection(
            "nap",
            &self.nap.model,
            self.nap.provider.as_deref(),
            self.nap.effort.as_deref(),
        )
    }

    pub fn fx_tag_selection(&self) -> Result<FxSelection, String> {
        parse_fx_selection(
            "tag",
            &self.tag.model,
            self.tag.provider.as_deref(),
            self.tag.effort.as_deref(),
        )
    }
}

pub fn memory_pass_notes(config: &AppConfig) -> Vec<String> {
    let mut notes = Vec::new();
    for (name, harness, pass, provider, effort) in [
        (
            "nap",
            config.nap_harness(),
            "nap",
            config.nap.provider.as_deref(),
            config.nap.effort.as_deref(),
        ),
        (
            "tag",
            config.tag_harness(),
            "tagging",
            config.tag.provider.as_deref(),
            config.tag.effort.as_deref(),
        ),
    ] {
        let slot = memory_slot(harness);
        if slot == MemorySlot::NoSlot {
            notes.push(format!(
                "{name}.harness {harness} has no one-shot pass; {pass} is off"
            ));
        } else if slot != MemorySlot::Ready(MemoryHarness::Fx) {
            if provider.is_some() {
                notes.push(format!(
                    "{name}.provider is only used with harness = \"fx\""
                ));
            }
            if effort.is_some() {
                notes.push(format!("{name}.effort is only used with harness = \"fx\""));
            }
        }
    }
    notes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<AppConfig, String> {
        AppConfig::parse_reporting_unknown(text, "test")
            .map(|(config, _)| config)
            .map_err(|error| error.to_string())
    }

    fn refused(text: &str) -> String {
        parse(text).unwrap_err()
    }

    #[test]
    fn tour_section_inherits_unless_a_known_field_is_set() {
        for section in ["", "[tour]", "[tour]\nunknown = 1"] {
            let config = parse(&format!("[claude]\nmodel = '--option'\n{section}")).unwrap();
            assert!(matches!(config.tour, TourSection::Inherit));
            assert_eq!(config.check_tour(), Ok(()));
            assert!(matches!(
                config.tour_selection(),
                Err(TourConfigError::InvalidModel)
            ));
        }
    }

    #[test]
    fn tour_errors_keep_the_wrong_field_and_allow_chat_to_load() {
        for (key, field) in [
            ("harness", TourField::Harness),
            ("model", TourField::Model),
            ("provider", TourField::Provider),
            ("effort", TourField::Effort),
        ] {
            let config = parse(&format!("[tour]\n{key} = 1")).unwrap();
            assert!(matches!(config.tour, TourSection::Custom(_)));
            let error = config.check_tour().unwrap_err();
            assert_eq!(error, TourConfigError::WrongType(field));
            assert_eq!(error.to_string(), format!("tour.{key} must be a string"));
            assert_eq!(config.tour_selection().err(), Some(error));
        }
    }

    #[test]
    fn fx_defaults_and_custom_provider_model_effort_round_trip() {
        let defaults = parse("[chat]\nharness = 'fx'").unwrap();
        assert_eq!(
            (defaults.nap_harness(), defaults.tag_harness()),
            ("fx", "fx")
        );
        assert_eq!(
            (
                defaults.chat.fx.provider.as_str(),
                defaults.chat.fx.model.as_str(),
                defaults.chat.fx.effort.as_str()
            ),
            ("google", "gemini-4-hydrogen", "low")
        );
        let serialized = toml::to_string(&defaults.chat).unwrap();
        assert_eq!(
            toml::from_str::<ChatSection>(&serialized).unwrap().fx,
            defaults.chat.fx
        );
        let custom = parse("[chat]\nharness = 'fx'\n[chat.fx]\nprovider = 'custom'\nmodel = 'alias'\neffort = 'extra'").unwrap();
        let ChatModel::Fx(selection) =
            resolve_chat_model(&custom.chat, cli("other-alias")).unwrap()
        else {
            panic!("fx expected")
        };
        assert_eq!(
            (
                selection.provider.as_str(),
                selection.model.as_str(),
                selection.effort.as_str()
            ),
            ("custom", "other-alias", "extra")
        );
        for value in ["", "bad model", "-bad", "bad\u{1b}"] {
            assert!(resolve_chat_model(&custom.chat, cli(value)).is_err());
        }
        for key in ["provider", "model", "effort"] {
            for value in [
                "",
                "two words",
                "-option",
                "tab\tvalue",
                "control\u{1b}value",
            ] {
                let encoded = format!("{value:?}").replace("\\u{1b}", "\\u001B");
                let text = format!("[chat.fx]\n{key} = {encoded}");
                assert!(parse(&text).is_err(), "{key}: {value:?}");
            }
        }
    }

    #[test]
    fn fx_effort_precedence_cli_wins_over_config_wins_over_default() {
        let default_cfg = parse("[chat]\nharness = 'fx'").unwrap();
        assert_eq!(
            resolve_chat_effort(&default_cfg.chat, None)
                .unwrap()
                .effort
                .as_str(),
            "low"
        );
        let configured = parse("[chat]\nharness = 'fx'\n[chat.fx]\neffort = 'medium'").unwrap();
        assert_eq!(
            resolve_chat_effort(&configured.chat, None)
                .unwrap()
                .effort
                .as_str(),
            "medium"
        );
        let high = FxEffort::parse("high").unwrap();
        assert_eq!(
            resolve_chat_effort(&configured.chat, Some(&high))
                .unwrap()
                .effort
                .as_str(),
            "high"
        );
        assert_eq!(
            resolve_chat_effort(&default_cfg.chat, Some(&high))
                .unwrap()
                .effort
                .as_str(),
            "high"
        );
        for harness in ["claude", "agy"] {
            let other = parse(&format!("[chat]\nharness = '{harness}'")).unwrap();
            assert!(resolve_chat_effort(&other.chat, None).is_ok(), "{harness}");
            let err = resolve_chat_effort(&other.chat, Some(&high)).unwrap_err();
            assert!(
                err.contains("--effort high") && err.contains(harness),
                "{err}"
            );
        }
    }

    #[test]
    fn gpt_model_is_accepted_only_by_fx_chat() {
        for harness in ["claude", "agy", "fx"] {
            let config = parse(&format!("[chat]\nharness = '{harness}'")).unwrap();
            assert_eq!(
                resolve_chat_model(&config.chat, cli("gpt-5")).is_ok(),
                harness == "fx",
                "{harness}"
            );
        }
    }

    #[test]
    fn chat_harness_accepts_only_claude_agy_fx() {
        for name in ["claude", "agy", "fx"] {
            assert!(parse(&format!("[chat]\nharness = '{name}'")).is_ok());
        }
        for name in ["", "codex", "cursor", "opencode"] {
            assert!(parse(&format!("[chat]\nharness = '{name}'")).is_err());
        }
    }

    #[test]
    fn fx_permission_overrides_take_precedence_and_reject_other_modes() {
        let config = parse("[chat]\nharness = 'fx'\npermissions = 'yolo'").unwrap();
        assert_eq!(
            config.active_chat_permission_mode(None, None).unwrap(),
            super::super::ChatPermissionMode::Fx(PermissionMode::Yolo)
        );
        assert_eq!(
            config
                .active_chat_permission_mode(Some("ask"), Some("yolo"))
                .unwrap(),
            super::super::ChatPermissionMode::Fx(PermissionMode::Ask)
        );
        for value in ["plan", "yolo", ""] {
            assert!(config
                .active_chat_permission_mode(Some(value), None)
                .is_err());
        }
        assert!(config
            .active_chat_permission_mode(None, Some("yolo"))
            .is_err());
    }

    #[test]
    fn chat_harness_defaults_to_claude() {
        let config = parse("").unwrap();
        assert_eq!(config.chat.harness, ChatHarness::Claude);
    }

    #[test]
    fn unknown_chat_harness_is_refused() {
        assert!(refused("[chat]\nharness = 'codex'").contains("unknown variant"));
    }

    #[test]
    fn an_agy_chat_needs_no_model() {
        let config = parse("[chat]\nharness = 'agy'").unwrap();
        assert!(resolve_chat_model(&config.chat, Vec::new()).is_ok());
    }

    #[test]
    fn claude_models_are_refused_on_agy_chat() {
        for model in ["haiku", "sonnet", "opus", "claude-opus-5"] {
            let text = format!("[chat]\nharness = 'agy'\n[chat.agy]\nmodel = '{model}'");
            assert!(refused(&text).contains("Gemini model"), "{model}");
        }
    }

    #[test]
    fn claude_harness_refuses_a_gemini_cli_model() {
        let config = parse("").unwrap();
        let error = resolve_chat_model(&config.chat, cli("gemini-4-neon-high")).unwrap_err();
        assert!(error.contains("is a Gemini model"), "{error}");
    }

    #[test]
    fn bad_agy_effort_is_refused() {
        let text =
            "[chat]\nharness = 'agy'\n[chat.agy]\nmodel = 'gemini-3-flash'\neffort = 'very high'";
        assert!(refused(text).contains("chat.agy.effort"));
    }

    #[test]
    fn good_agy_chat_is_accepted() {
        let text = "[chat]\nharness = 'agy'\n[chat.agy]\nmodel = 'gemini-3-flash'\neffort = 'high'";
        assert_eq!(parse(text).unwrap().chat.harness, ChatHarness::Agy);
    }

    #[test]
    fn chat_claude_model_is_the_fallback_for_the_cli_model() {
        let config = parse("[chat.claude]\nmodel = 'opus'").unwrap();
        assert_eq!(
            claude_model_args(&config.chat, Vec::new()),
            ["--model", "opus"]
        );
        let cli = vec!["--model".to_string(), "sonnet".to_string()];
        assert_eq!(claude_model_args(&config.chat, cli.clone()), cli);
    }

    fn cli(model: &str) -> Vec<String> {
        vec!["--model".to_string(), model.to_string()]
    }

    const AGY_CHAT: &str = "[chat]\nharness = 'agy'\n[chat.agy]\nmodel = 'gemini-3-flash'\neffort = 'high'\n[chat.claude]\nmodel = 'opus'";

    #[test]
    fn claude_harness_resolves_the_claude_fallback_and_ignores_agy_settings() {
        let config =
            parse("[chat.claude]\nmodel = 'opus'\n[chat.agy]\nmodel = 'gemini-3-flash'").unwrap();
        assert_eq!(
            resolve_chat_model(&config.chat, Vec::new()),
            Ok(ChatModel::Claude(cli("opus")))
        );
        assert_eq!(
            resolve_chat_model(&config.chat, cli("sonnet")),
            Ok(ChatModel::Claude(cli("sonnet")))
        );
    }

    #[test]
    fn agy_harness_takes_the_cli_model_before_the_configured_one() {
        let config = parse(AGY_CHAT).unwrap();
        let agy = |model: &str| ChatModel::Agy {
            model: Some(model.to_string()),
            effort: Some("high".to_string()),
        };
        assert_eq!(
            resolve_chat_model(&config.chat, cli("gemini-3-pro")),
            Ok(agy("gemini-3-pro"))
        );
        assert_eq!(
            resolve_chat_model(&config.chat, Vec::new()),
            Ok(agy("gemini-3-flash"))
        );
    }

    #[test]
    fn agy_harness_refuses_a_claude_cli_model() {
        let config = parse(AGY_CHAT).unwrap();
        for model in ["haiku", "sonnet", "opus", "claude-opus-5"] {
            let error = resolve_chat_model(&config.chat, cli(model)).unwrap_err();
            assert!(error.contains("is a claude model"), "{error}");
        }
    }

    #[test]
    fn ignored_extras_are_empty_for_claude_and_only_flag_claude_only_settings_for_agy() {
        let config =
            parse("[chat]\nuser_settings = true\nskills = ['/s']\n[claude]\nconfig_dir = '/c'")
                .unwrap();
        assert!(ignored_extras(&config, ChatHarness::Claude).is_empty());
        let agy = ignored_extras(&config, ChatHarness::Agy);
        assert_eq!(agy.len(), 2);
        assert!(agy[0].starts_with("chat.user_settings"));
        assert!(agy[1].starts_with("claude.config_dir"));
        let bare = ignored_extras(&AppConfig::new(), ChatHarness::Agy);
        assert!(bare.is_empty());
        let skills_only = parse("[chat]\nskills = ['/s']").unwrap();
        assert!(ignored_extras(&skills_only, ChatHarness::Agy).is_empty());
    }

    #[test]
    fn ignored_extras_notes_chat_agy_permission_mode_under_yolo() {
        let config = parse(
            "[chat]\nharness = 'agy'\npermissions = 'yolo'\n[chat.agy]\npermission_mode = 'plan'",
        )
        .unwrap();
        let notes = ignored_extras(&config, ChatHarness::Agy);
        assert!(
            notes
                .iter()
                .any(|note| note.starts_with("chat.agy.permission_mode:")),
            "{notes:?}"
        );
        let ask_config = parse(
            "[chat]\nharness = 'agy'\npermissions = 'ask'\n[chat.agy]\npermission_mode = 'plan'",
        )
        .unwrap();
        assert!(ignored_extras(&ask_config, ChatHarness::Agy).is_empty());
        assert!(ignored_extras(&config, ChatHarness::Claude).is_empty());
    }

    #[test]
    fn a_claude_tmux_memory_harness_is_a_config_error() {
        for key in ["nap", "tag"] {
            let parsed = parse(&format!("[{key}]\nharness = 'claude-tmux'"));
            let expected = format!("{key}.harness must be {}", MemoryHarness::NAMES);
            assert!(
                parsed
                    .as_ref()
                    .is_err_and(|error| error.contains(&expected)),
                "{key}: accepted = {}",
                parsed.is_ok()
            );
        }
    }

    #[test]
    fn a_harness_without_a_memory_slot_is_a_note_not_an_error() {
        let config = parse("[nap]\nharness = 'opencode'\n[tag]\nharness = 'opencode'").unwrap();
        assert_eq!(
            memory_pass_notes(&config),
            [
                "nap.harness opencode has no one-shot pass; nap is off",
                "tag.harness opencode has no one-shot pass; tagging is off",
            ]
        );
        assert!(memory_pass_notes(&AppConfig::new()).is_empty());
    }

    #[test]
    fn an_unknown_memory_harness_lists_every_memory_harness() {
        for (text, key) in [
            ("[nap]\nharness = 'agyy'", "nap.harness"),
            ("[tag]\nharness = 'agyy'", "tag.harness"),
        ] {
            let error = parse(text).unwrap_err();
            assert!(
                error.contains(&format!("{key} must be {}", MemoryHarness::NAMES)),
                "{error}"
            );
        }
    }

    #[test]
    fn an_agy_tag_with_the_inherited_model_uses_the_agy_default() {
        assert!(parse("[tag]\nharness = 'agy'").is_ok());
    }

    const AGY_ONLY: &str = "[chat]\nharness = 'agy'";

    #[test]
    fn an_unset_nap_and_tag_harness_follow_an_agy_chat() {
        let config = parse(AGY_ONLY).unwrap();
        assert_eq!((config.nap_harness(), config.tag_harness()), ("agy", "agy"));
    }

    #[test]
    fn an_explicit_claude_tag_harness_wins_over_an_agy_chat() {
        let config = parse(&format!("{AGY_ONLY}\n[tag]\nharness = 'claude'")).unwrap();
        assert_eq!(
            (config.nap_harness(), config.tag_harness()),
            ("agy", "claude")
        );
    }

    #[test]
    fn a_claude_chat_keeps_haiku_for_nap_and_tag() {
        let config = AppConfig::new();
        assert_eq!(
            (config.nap_harness(), config.tag_harness()),
            ("claude", "claude")
        );
        assert_eq!(
            (&*config.nap.model, &*config.tag.model),
            ("haiku", ralph_core::chat_memory::TAG_MODEL)
        );
    }

    #[test]
    fn passes_that_follow_an_agy_chat_emit_no_note() {
        assert!(memory_pass_notes(&parse(AGY_ONLY).unwrap()).is_empty());
        let tag_only = parse(&format!("{AGY_ONLY}\n[nap]\nharness = 'claude'")).unwrap();
        assert!(memory_pass_notes(&tag_only).is_empty());
        let pinned = format!("{AGY_ONLY}\n[nap]\nharness = 'claude'\n[tag]\nharness = 'claude'");
        assert!(memory_pass_notes(&parse(&pinned).unwrap()).is_empty());
    }

    #[test]
    fn cursor_runs_nap_and_tag_with_no_note() {
        let config = parse("[nap]\nharness = 'cursor'\n[tag]\nharness = 'cursor'").unwrap();
        assert!(memory_pass_notes(&config).is_empty());
    }

    #[test]
    fn nap_and_tag_parse_fx_selection_and_reject_bad_provider_or_effort() {
        let inherited = parse("[nap]\nharness = 'fx'\n[tag]\nharness = 'fx'").unwrap();
        assert_eq!(inherited.fx_nap_selection().unwrap().model, None);
        assert_eq!(inherited.fx_tag_selection().unwrap().model, None);

        let full = parse(
            "[nap]\nharness = 'fx'\nprovider = 'google'\nmodel = 'gemini-4-hydrogen'\neffort = 'low'\n\
             [tag]\nharness = 'fx'\nprovider = 'gateway'\nmodel = 'anthropic/claude-haiku-4.5'\neffort = 'auto'",
        )
        .unwrap();
        let nap = full.fx_nap_selection().unwrap();
        assert_eq!(nap.provider.as_ref().map(|p| p.as_str()), Some("google"));
        assert_eq!(
            nap.model.as_ref().map(|m| m.as_str()),
            Some("gemini-4-hydrogen")
        );
        assert_eq!(nap.effort.as_ref().map(|e| e.as_str()), Some("low"));
        let tag = full.fx_tag_selection().unwrap();
        assert_eq!(
            tag.model.as_ref().map(|m| m.as_str()),
            Some("anthropic/claude-haiku-4.5")
        );

        for bad in [
            "[nap]\nharness = 'fx'\nprovider = ''",
            "[nap]\nharness = 'fx'\nprovider = '-google'",
            "[tag]\nharness = 'fx'\neffort = 'very high'",
            "[tag]\nharness = 'fx'\neffort = '-low'",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
