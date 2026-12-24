use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServeMode {
    Start,
    Utility,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreChoiceError {
    Environment(String),
    Runtime(PathBuf),
}
impl std::fmt::Display for StoreChoiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Environment(value) => write!(f, "Store comes from --store or ./.ralph, never RALPH_CHAT_STORE. Unset RALPH_CHAT_STORE (set to {value})"),
            Self::Runtime(store) => write!(f, "The default store {} is ralph's runtime directory. Pass --store <DIR>", store.display()),
        }
    }
}
impl std::error::Error for StoreChoiceError {}

pub fn serve_store_gate(env: Option<&str>) -> Result<(), StoreChoiceError> {
    match env.filter(|value| !value.trim().is_empty()) {
        Some(value) => Err(StoreChoiceError::Environment(value.to_owned())),
        None => Ok(()),
    }
}

pub fn resolve_serve_store(
    flag: Option<&Path>,
    env: Option<&str>,
    cwd: &Path,
    home: Option<&Path>,
    mode: ServeMode,
) -> Result<PathBuf, StoreChoiceError> {
    if mode == ServeMode::Start || flag.is_none() {
        serve_store_gate(env)?;
    }
    match flag {
        Some(dir) => Ok(cwd.join(dir)),
        None => {
            let store = cwd.join(".ralph");
            match home {
                Some(home) if store == home.join(".ralph") => Err(StoreChoiceError::Runtime(store)),
                _ => Ok(store),
            }
        }
    }
}

pub fn serve_refusal(store: &Path, holder: Option<u32>) -> String {
    let by = holder
        .map(|pid| format!(" by pid {pid}"))
        .unwrap_or_default();
    format!(
        "ralph serve: store {} is in use{by}; stop that chat or serve first",
        store.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_resolution_errors_do_not_name_the_wrong_command() {
        let cwd = Path::new("/home/u");
        let env = serve_store_gate(Some("other")).unwrap_err().to_string();
        let runtime = resolve_serve_store(None, None, cwd, Some(cwd), ServeMode::Utility)
            .unwrap_err()
            .to_string();
        assert!(!env.contains("ralph serve") && !runtime.contains("ralph serve"));
    }

    #[test]
    fn an_unset_or_blank_env_passes() {
        assert!(serve_store_gate(None).is_ok());
        assert!(serve_store_gate(Some("")).is_ok());
        assert!(serve_store_gate(Some("  \t")).is_ok());
    }

    #[test]
    fn a_set_env_is_refused_and_named() {
        let error = serve_store_gate(Some("/tmp/other"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("--store"), "{error}");
        assert!(error.contains("RALPH_CHAT_STORE"), "{error}");
        assert!(error.contains("/tmp/other"), "{error}");
    }

    #[test]
    fn the_refusal_names_store_holder_and_command() {
        let message = serve_refusal(std::path::Path::new("/s/x"), Some(42));
        assert!(message.contains("ralph serve"), "{message}");
        assert!(message.contains("/s/x"), "{message}");
        assert!(message.contains("pid 42"), "{message}");
        assert!(!serve_refusal(std::path::Path::new("/s/x"), None).contains("pid"));
    }

    #[test]
    fn omitted_store_defaults_to_dot_ralph() {
        let cwd = std::path::Path::new("/work/repo");
        let home = std::path::Path::new("/home/u");
        for mode in [ServeMode::Start, ServeMode::Utility] {
            for env in [None, Some(""), Some("  \t")] {
                assert_eq!(
                    resolve_serve_store(None, env, cwd, Some(home), mode),
                    Ok(std::path::PathBuf::from("/work/repo/.ralph"))
                );
            }
        }
    }

    #[test]
    fn omitted_store_in_home_is_refused_in_every_mode() {
        let home = std::path::Path::new("/home/u");
        for mode in [ServeMode::Start, ServeMode::Utility] {
            let err = resolve_serve_store(None, None, home, Some(home), mode)
                .unwrap_err()
                .to_string();
            assert!(err.contains("--store"), "{err}");
            assert!(!err.contains("RALPH_CHAT_STORE"), "{err}");
            assert_eq!(
                resolve_serve_store(None, None, &home.join("project"), Some(home), mode),
                Ok(home.join("project/.ralph"))
            );
        }
    }

    #[test]
    fn env_var_refusal_rules_across_modes() {
        let cwd = std::path::Path::new("/work/repo");
        let home = std::path::Path::new("/home/u");
        let explicit = std::path::Path::new("custom");
        for flag in [None, Some(explicit)] {
            let err =
                resolve_serve_store(flag, Some("/tmp/other"), cwd, Some(home), ServeMode::Start)
                    .unwrap_err()
                    .to_string();
            assert!(err.contains("RALPH_CHAT_STORE"), "{err}");
            assert!(err.contains("/tmp/other"), "{err}");
        }
        let util_err = resolve_serve_store(
            None,
            Some("/tmp/other"),
            cwd,
            Some(home),
            ServeMode::Utility,
        )
        .unwrap_err()
        .to_string();
        assert!(util_err.contains("RALPH_CHAT_STORE"), "{util_err}");
        assert_eq!(
            resolve_serve_store(
                Some(explicit),
                Some("/tmp/other"),
                cwd,
                Some(home),
                ServeMode::Utility
            ),
            Ok(std::path::PathBuf::from("/work/repo/custom"))
        );
    }

    #[test]
    fn explicit_store_resolves_against_cwd_in_every_mode() {
        let cwd = std::path::Path::new("/work/repo");
        let home = std::path::Path::new("/home/u");
        for mode in [ServeMode::Start, ServeMode::Utility] {
            assert_eq!(
                resolve_serve_store(
                    Some(std::path::Path::new("sub")),
                    None,
                    cwd,
                    Some(home),
                    mode
                ),
                Ok(std::path::PathBuf::from("/work/repo/sub"))
            );
            assert_eq!(
                resolve_serve_store(
                    Some(std::path::Path::new("/abs/store")),
                    None,
                    cwd,
                    Some(home),
                    mode
                ),
                Ok(std::path::PathBuf::from("/abs/store"))
            );
            assert_eq!(
                resolve_serve_store(
                    Some(std::path::Path::new(".ralph")),
                    None,
                    home,
                    Some(home),
                    mode
                ),
                Ok(std::path::PathBuf::from("/home/u/.ralph"))
            );
        }
    }
}
