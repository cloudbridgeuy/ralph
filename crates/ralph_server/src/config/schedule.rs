use super::{config_path, AppConfig, ConfigError, STORE_LAYER};
use ralph_core::worker::{require_unattended, HarnessId};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScheduleSection {
    #[serde(default)]
    pub harness: HarnessId,
    #[serde(default)]
    pub model: Option<String>,
}

impl ScheduleSection {
    pub fn load() -> Result<Self, ConfigError> {
        let store_file = STORE_LAYER.get().map(|dir| dir.join("config.toml"));
        Self::load_from(&config_path(), store_file.as_deref())
    }

    fn load_from(global: &Path, store: Option<&Path>) -> Result<Self, ConfigError> {
        AppConfig::load_layers(global, store).map(|config| config.schedule)
    }

    pub fn errors(&self) -> impl Iterator<Item = String> {
        let harness = require_unattended(self.harness)
            .err()
            .map(|refusal| format!("[schedule] harness: {refusal}"));
        let model = self
            .model
            .as_deref()
            .filter(|model| model.is_empty() || model.contains(char::is_whitespace))
            .map(|_| "[schedule] model must be non-empty with no whitespace".to_string());
        harness.into_iter().chain(model)
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;

    fn layers(global: &str, store: &str) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let global_file = dir.path().join("global.toml");
        let store_file = dir.path().join("store.toml");
        fs::write(&global_file, global).unwrap();
        fs::write(&store_file, store).unwrap();
        (dir, global_file, store_file)
    }

    fn schedule_table(global: &str, store: &str) -> Option<toml::Value> {
        let (_dir, global, store) = layers(global, store);
        let config = AppConfig::load_layers(&global, Some(&store)).unwrap();
        let all = toml::Value::try_from(config).unwrap();
        all.get("schedule").cloned()
    }

    fn table(text: &str) -> Option<toml::Value> {
        Some(toml::from_str(text).unwrap())
    }

    #[test]
    fn an_unset_schedule_is_claude_with_no_model() {
        assert_eq!(schedule_table("", ""), table("harness = \"claude\""));
    }

    #[test]
    fn a_broken_store_config_stops_the_start() {
        for broken in ["[schedule", "[schedule]\nharness = \"nope\""] {
            let (_dir, global, store) = layers("[schedule]\nharness = \"codex\"", broken);
            let error = ScheduleSection::load_from(&global, Some(&store))
                .map_err(|error| error.to_string())
                .map(|schedule| schedule.harness);
            assert!(
                matches!(&error, Err(text) if text.contains("store.toml")),
                "{error:?}"
            );
        }
    }

    #[test]
    fn a_store_overrides_one_schedule_key_and_keeps_the_other() {
        assert_eq!(
            schedule_table(
                "[schedule]\nharness = \"codex\"\nmodel = \"a\"",
                "[schedule]\nmodel = \"b\""
            ),
            table("harness = \"codex\"\nmodel = \"b\"")
        );
    }
}
