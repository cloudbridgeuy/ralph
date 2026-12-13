use crate::chat::mute::{configured_alerts, run_once};
use crate::chat::session::store_dir;
use crate::cli::MuteArgs;
use chrono::{Local, Utc};
use ralph_core::chat_mute::{format_outcome, parse_cli_mute, MuteAction, MuteSurface};
use ralph_core::chat_thread::config_root;
use ralph_server::config::{config_path, AppConfig};
use std::error::Error;
use std::path::Path;

pub(crate) fn run(args: MuteArgs) -> Result<(), Box<dyn Error>> {
    let words: Vec<&str> = args.words.iter().map(String::as_str).collect();
    let action = parse_cli_mute(&words, args.sound)?;
    let store = store_dir(args.store)?;
    println!("{}", reply(&config_path(), &store, action)?);
    Ok(())
}

fn reply(global: &Path, store: &Path, action: MuteAction) -> Result<String, Box<dyn Error>> {
    let store_config = config_root(store).join("config.toml");
    let config = AppConfig::load_layers(global, Some(&store_config))?;
    let outcome = run_once(store, action)?;
    let alerts = configured_alerts(&config.chat);
    Ok(format_outcome(
        &outcome,
        &alerts,
        MuteSurface::Cli,
        Utc::now(),
        &Local,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_mute::{mute_path, MuteAction};
    use tempfile::TempDir;

    fn status() -> MuteAction {
        MuteAction::Status
    }

    fn on() -> MuteAction {
        MuteAction::Start {
            scope: ralph_core::chat_mute::MuteScope::All,
            span: ralph_core::chat_mute::MuteSpan::Open,
        }
    }

    #[test]
    fn a_broken_store_config_writes_no_mute() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("config.toml"), "[chat\n").unwrap();
        let global = dir.path().join("missing-global.toml");
        assert!(reply(&global, dir.path(), on()).is_err());
        assert!(!mute_path(dir.path()).exists());
    }

    #[test]
    fn a_thread_store_reads_the_root_config() {
        let dir = TempDir::new().unwrap();
        let config = "[chat]\ninbox_alert_sound = false\ninbox_alert_notification = true\n";
        std::fs::write(dir.path().join("config.toml"), config).unwrap();
        let global = dir.path().join("missing-global.toml");
        let thread = dir.path().join("threads").join("t3");
        let text = reply(&global, &thread, status()).unwrap();
        assert_eq!(text, "Not muted. Sound: off (config). Notification: on.");
    }

    #[test]
    fn an_open_mute_names_the_cli_unmute() {
        let dir = TempDir::new().unwrap();
        let global = dir.path().join("missing-global.toml");
        let text = reply(&global, dir.path(), on()).unwrap();
        assert_eq!(text, "Muted; ralph mute off to end it.");
        assert!(mute_path(dir.path()).exists());
    }
}
