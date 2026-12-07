use ralph_core::inbox_alert::{osc9, Alert, NOTIFICATION_TITLE};
use ralph_server::subprocess::spawn_detached;
use ralph_server::warn::warn_if_err;
use std::io::{self, Write};
use std::process::Command;

pub(crate) const TMUX_PANE_ENV: &str = "TMUX_PANE";
const SOUND_FILE: &str = "/System/Library/Sounds/Glass.aiff";
const BELL: &str = "\x07";

pub(crate) fn write_terminal(text: &str) -> io::Result<()> {
    let mut stdout = io::stdout();
    stdout.write_all(text.as_bytes())?;
    stdout.flush()
}

fn play_sound() -> io::Result<()> {
    if cfg!(target_os = "macos") {
        spawn_detached(Command::new("afplay").arg(SOUND_FILE))
    } else {
        write_terminal(BELL)
    }
}

fn notify(body: &str) -> io::Result<()> {
    if cfg!(target_os = "macos") {
        spawn_detached(Command::new("osascript").args([
            "-e",
            "on run argv",
            "-e",
            "display notification (item 2 of argv) with title (item 1 of argv)",
            "-e",
            "end run",
            NOTIFICATION_TITLE,
            body,
        ]))
    } else {
        write_terminal(&osc9(body, std::env::var_os(TMUX_PANE_ENV).is_some()))
    }
}

pub fn deliver(alert: &Alert) {
    if alert.sound {
        warn_if_err(play_sound(), "Failed to play inbox sound");
    }
    if let Some(body) = &alert.notification {
        warn_if_err(notify(body), "Failed to send inbox notification");
    }
}
