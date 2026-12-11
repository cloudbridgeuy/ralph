use ralph_core::chat_capabilities::ChatCapabilities;
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCapabilitiesSection {
    #[serde(default = "default_true")]
    pub workers: bool,
    #[serde(default = "default_true")]
    pub watches: bool,
    #[serde(default = "default_true")]
    pub schedule: bool,
    #[serde(default = "default_true")]
    pub send_it: bool,
    #[serde(default = "default_true")]
    pub stage: bool,
    #[serde(default = "default_true")]
    pub changes: bool,
    #[serde(default = "default_true")]
    pub images: bool,
    #[serde(default)]
    pub spec_ui: bool,
}

impl Default for ChatCapabilitiesSection {
    fn default() -> Self {
        Self {
            workers: true,
            watches: true,
            schedule: true,
            send_it: true,
            stage: true,
            changes: true,
            images: true,
            spec_ui: false,
        }
    }
}

impl From<ChatCapabilitiesSection> for ChatCapabilities {
    fn from(section: ChatCapabilitiesSection) -> Self {
        Self {
            workers: section.workers,
            watches: section.watches,
            schedule: section.schedule,
            send_it: section.send_it,
            stage: section.stage,
            changes: section.changes,
            images: section.images,
            spec_ui: section.spec_ui,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;

    #[test]
    fn store_capabilities_table_overrides_single_key_from_global() {
        let dir = tempfile::tempdir().unwrap();
        let global = dir.path().join("global.toml");
        let store = dir.path().join("store.toml");
        std::fs::write(
            &global,
            "[chat.capabilities]\nworkers = false\nspec_ui = true\n",
        )
        .unwrap();
        std::fs::write(&store, "[chat.capabilities]\nworkers = true\n").unwrap();
        let config = AppConfig::load_layers(&global, Some(&store)).unwrap();
        let caps = ChatCapabilities::from(config.chat.capabilities);
        assert!(caps.workers);
        assert!(caps.spec_ui);
        assert!(caps.watches);
        assert!(caps.images);
    }

    #[test]
    fn default_config_capabilities_match_core_defaults() {
        let caps = ChatCapabilities::from(AppConfig::new().chat.capabilities);
        assert_eq!(caps, ChatCapabilities::default());
    }
}
