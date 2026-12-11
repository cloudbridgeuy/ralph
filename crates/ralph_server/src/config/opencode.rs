use super::permissions::permission_setting;
use ralph_core::worker::PermissionMode;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OpencodeSection {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub permissions: Option<toml::Value>,
}

impl OpencodeSection {
    pub fn permissions_setting(&self) -> (PermissionMode, Option<String>) {
        permission_setting("opencode", self.permissions.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn opencode_model_parses_and_defaults_to_unset() {
        let config: AppConfig =
            toml::from_str("[opencode]\nmodel = \"openai/gpt-5.6-luna\"\n").unwrap();
        assert_eq!(
            config.opencode.model.as_deref(),
            Some("openai/gpt-5.6-luna")
        );
        assert_eq!(AppConfig::new().opencode.model, None);
    }

    #[test]
    fn opencode_permissions_default_to_ask_and_warn_on_a_bad_value() {
        let temp_dir = TempDir::new().unwrap();
        let path = temp_dir.path().join("config.toml");
        assert_eq!(
            AppConfig::new().opencode.permissions_setting(),
            (PermissionMode::Ask, None)
        );
        fs::write(&path, "[opencode]\npermissions = \"yolo\"\n").unwrap();
        let config = AppConfig::load_layers(&path, None).unwrap();
        assert_eq!(
            config.opencode.permissions_setting(),
            (PermissionMode::Yolo, None)
        );
        for value in ["\"always\"", "true", "[1]"] {
            fs::write(
                &path,
                format!("[opencode]\npermissions = {value}\nmodel = \"p/m\"\n"),
            )
            .unwrap();
            let config = AppConfig::load_layers(&path, None).unwrap();
            assert_eq!(config.opencode.model.as_deref(), Some("p/m"));
            let (mode, warning) = config.opencode.permissions_setting();
            assert_eq!(mode, PermissionMode::Ask);
            assert!(warning.is_some());
        }
    }
}
