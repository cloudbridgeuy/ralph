use crate::chat_backend::Caps;
use crate::chat_memory::FxModel;
use crate::chat_thread::ThreadMeta;

pub const THREAD_MODEL_ALIASES: [&str; 3] = ["sonnet", "opus", "haiku"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadHarness {
    Claude,
    Agy,
    Fx,
}

impl ThreadHarness {
    pub fn from_name(name: &str) -> Self {
        match name {
            "agy" => Self::Agy,
            "fx" => Self::Fx,
            _ => Self::Claude,
        }
    }

    pub fn from_caps(caps: &Caps) -> Self {
        Self::from_name(caps.harness)
    }
}

pub fn with_model(meta: &ThreadMeta, model: Option<&str>) -> Option<ThreadMeta> {
    model
        .filter(|model| meta.model.as_deref() != Some(*model))
        .map(|model| ThreadMeta {
            model: Some(model.to_string()),
            ..meta.clone()
        })
}

pub fn build_model_args(model: Option<&str>) -> Vec<String> {
    model.map_or_else(Vec::new, |model| {
        vec!["--model".to_string(), model.to_string()]
    })
}

pub fn parse_thread_model(model: &str) -> Result<FxModel, String> {
    FxModel::parse(model).map_err(|err| format!("'{model}' is not a thread model: {err}"))
}

pub fn parse_thread_model_for(harness: ThreadHarness, model: &str) -> Result<FxModel, String> {
    match harness {
        ThreadHarness::Fx => parse_thread_model(model).map_err(|_| {
            format!(
                "'{model}' is not a valid model for fx chat. Use any non-empty model token without whitespace, control characters, or a leading '-'."
            )
        }),
        ThreadHarness::Claude if is_claude_model(model) => parse_thread_model(model),
        ThreadHarness::Claude => Err(format!(
            "'{model}' is not a model for claude chat. Use sonnet, opus, haiku, or a claude-* model id."
        )),
        ThreadHarness::Agy if is_gemini_model(model) => parse_thread_model(model),
        ThreadHarness::Agy => Err(format!(
            "'{model}' is not a model for agy chat. Use a gemini-* model id."
        )),
    }
}

fn prefixed_id(model: &str, prefix: &str) -> bool {
    model
        .strip_prefix(prefix)
        .is_some_and(|rest| !rest.is_empty())
        && !model
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
}

pub fn is_claude_model(model: &str) -> bool {
    THREAD_MODEL_ALIASES.contains(&model) || prefixed_id(model, "claude-")
}

pub fn is_gemini_model(model: &str) -> bool {
    prefixed_id(model, "gemini-")
}

pub fn validate_thread_model(model: &str) -> Result<(), String> {
    parse_thread_model(model).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_meta_round_trips_model_and_reads_files_without_one() {
        let text = r#"{"base":1,"created":"t","model":"haiku"}"#;
        let meta: ThreadMeta = serde_json::from_str(text).unwrap();
        assert_eq!(meta.model.as_deref(), Some("haiku"));
        assert_eq!(serde_json::to_string(&meta).unwrap(), text);
        let old: ThreadMeta = serde_json::from_str(r#"{"base":1,"created":"t"}"#).unwrap();
        assert_eq!(old.model, None);
    }

    fn meta(model: Option<&str>) -> ThreadMeta {
        ThreadMeta {
            name: None,
            base: 1,
            created: "t".to_string(),
            merged: None,
            parked: None,
            auto: None,
            model: model.map(str::to_string),
            closed: false,
            refused: None,
        }
    }

    #[test]
    fn with_model_changes_only_when_a_different_model_is_given() {
        assert_eq!(with_model(&meta(None), None), None);
        assert_eq!(with_model(&meta(Some("opus")), None), None);
        assert_eq!(with_model(&meta(Some("opus")), Some("opus")), None);
        assert_eq!(
            with_model(&meta(Some("opus")), Some("haiku")),
            Some(meta(Some("haiku")))
        );
        assert_eq!(
            with_model(&meta(None), Some("haiku")),
            Some(meta(Some("haiku")))
        );
    }

    #[test]
    fn model_args_are_a_flag_pair_only_when_a_model_is_set() {
        assert_eq!(build_model_args(None), Vec::<String>::new());
        assert_eq!(build_model_args(Some("haiku")), ["--model", "haiku"]);
    }

    #[test]
    fn thread_models_accept_any_fx_model_token_while_family_checks_stay_strict() {
        for ok in [
            "sonnet",
            "opus",
            "haiku",
            "claude-haiku-4-5",
            "claude-x",
            "gemini-4-neon-high",
            "gemini-4-neon",
            "gemini-3.8-flash-low",
            "gpt-5",
            "anthropic/claude-haiku-4.5",
            "custom-alias",
        ] {
            assert_eq!(parse_thread_model(ok).unwrap().as_str(), ok, "{ok}");
            assert_eq!(validate_thread_model(ok), Ok(()), "{ok}");
        }
        assert!(is_claude_model("opus"));
        assert!(is_claude_model("claude-opus-5"));
        assert!(!is_claude_model("gemini-4-neon-high"));
        assert!(!is_claude_model("gpt-5"));
        assert!(!is_claude_model("claude-"));
        assert!(is_gemini_model("gemini-4-neon-high"));
        assert!(!is_gemini_model("opus"));
        assert!(!is_gemini_model("gpt-5"));
        assert!(!is_gemini_model("gemini-"));
        for bad in [
            "",
            "-bad",
            "--model",
            "claude-a b",
            "claude-a\tb",
            "gemini-4 neon",
            "bad\u{1b}model",
            " haiku",
        ] {
            let err = parse_thread_model(bad).unwrap_err();
            assert!(err.contains("is not a thread model"), "{bad}: {err}");
            assert!(validate_thread_model(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parse_thread_model_for_checks_harness_rules() {
        for ok in ["sonnet", "opus", "haiku", "claude-haiku-4-5"] {
            assert_eq!(
                parse_thread_model_for(ThreadHarness::Claude, ok)
                    .unwrap()
                    .as_str(),
                ok
            );
        }
        for bad in ["gpt-5", "Opus", "gemini-4-neon-high", "claude-"] {
            let err = parse_thread_model_for(ThreadHarness::Claude, bad).unwrap_err();
            assert!(
                err.contains("claude chat") && err.contains("sonnet, opus, haiku"),
                "{bad}: {err}"
            );
        }
        assert_eq!(
            parse_thread_model_for(ThreadHarness::Agy, "gemini-4-neon-high")
                .unwrap()
                .as_str(),
            "gemini-4-neon-high"
        );
        for bad in ["gpt-5", "opus", "haiku", "claude-haiku-4-5", "gemini-"] {
            let err = parse_thread_model_for(ThreadHarness::Agy, bad).unwrap_err();
            assert!(
                err.contains("agy chat") && err.contains("gemini-*"),
                "{bad}: {err}"
            );
        }
        for ok in [
            "gpt-5",
            "anthropic/claude-haiku-4.5",
            "gemini-4-neon-high",
            "haiku",
            "Opus",
        ] {
            assert_eq!(
                parse_thread_model_for(ThreadHarness::Fx, ok)
                    .unwrap()
                    .as_str(),
                ok
            );
        }
        for bad in ["", "-bad", "a b", "bad\u{1b}x"] {
            let err = parse_thread_model_for(ThreadHarness::Fx, bad).unwrap_err();
            assert!(err.contains("fx chat"), "{bad}: {err}");
        }
    }
}
