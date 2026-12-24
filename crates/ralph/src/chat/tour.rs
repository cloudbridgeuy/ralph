mod player;
mod source;
pub(crate) mod writer;

#[cfg(test)]
mod tests;

use ralph_core::tour::{self, CheckedBundle, Evidence};
use ralph_core::worker::WorkerId;
use std::cell::{Cell, RefCell};
use std::io::{self, Write};
use std::path::Path;

#[derive(Debug)]
pub(crate) enum TourError {
    Cancelled,
    Failed(String),
}

impl From<String> for TourError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

impl std::fmt::Display for TourError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("Tour cancelled. A charge may apply."),
            Self::Failed(message) => write!(f, "Tour failed: {message}"),
        }
    }
}

fn closing_line(error: &TourError, worker: &WorkerId) -> String {
    match error {
        TourError::Failed(message) if message.contains("/diff worker") => error.to_string(),
        _ => format!("{error} Use /diff worker {worker}."),
    }
}

fn check_version(version: &str) -> Result<(), String> {
    let mut parts = version.split('.');
    let major = parts.next().and_then(|value| value.parse::<u64>().ok());
    let minor = parts.next().and_then(|value| value.parse::<u64>().ok());
    match (major, minor) {
        (Some(major), Some(minor)) if major > 0 || minor >= 12 => Ok(()),
        _ => Err(format!(
            "/tour needs Neovim 0.12 or newer; detected {version}. Upgrade or repair Neovim, then try again."
        )),
    }
}

struct Written {
    raw: String,
    evidence: Option<Evidence>,
}

impl From<String> for Written {
    fn from(raw: String) -> Self {
        Self {
            raw,
            evidence: None,
        }
    }
}

fn run_with<R: Into<Written>>(
    evidence: &Evidence,
    ticket: Option<&str>,
    probe: impl FnOnce() -> Result<String, String>,
    write: impl FnOnce(&str) -> Result<R, TourError>,
    play: impl FnOnce(&CheckedBundle) -> Result<(), String>,
) -> Result<(), TourError> {
    check_version(&probe()?)?;
    let ticket = ticket
        .filter(|ticket| !ticket.trim().is_empty())
        .ok_or_else(|| "Worker has no ticket".to_owned())?;
    let written = write(ticket)?.into();
    let checked = tour::check(&written.raw, written.evidence.as_ref().unwrap_or(evidence))
        .map_err(|error| error.to_string())?;
    Ok(play(&checked)?)
}

pub(super) fn run(
    store: &Path,
    cwd: &Path,
    worker: &WorkerId,
    out: &mut dyn Write,
) -> io::Result<()> {
    if let Err(error) = run_local(store, cwd, worker, out) {
        writeln!(out, "{}", closing_line(&error, worker))?;
    }
    out.flush()
}

fn run_local(
    store: &Path,
    cwd: &Path,
    worker: &WorkerId,
    out: &mut dyn Write,
) -> Result<(), TourError> {
    let mut pinned = source::capture(store, cwd, worker)?;
    pinned.write_skips(out)?;
    let ticket = pinned.ticket()?;
    let root = Path::new("/tmp/ralph-plans");
    source::gather_logs(&mut pinned, root, &ticket.key)?;
    let player = RefCell::new(None);
    let launched = Cell::new(None);
    run_with(
        &pinned.evidence,
        Some(&ticket.key),
        || {
            let ready = player::probe()?;
            let version = ready.version.clone();
            player.replace(Some(ready));
            Ok(version)
        },
        |_| {
            let (_, title, body) = source::ticket(&pinned)?;
            let mut brief = source::brief(root, &ticket.key)?;
            let writer = writer::Writer::prepare(store, worker)?;
            brief.recheck_before()?;
            let prompt = source::prompt(&title, &body, &pinned, &brief)?;
            pinned.recheck()?;
            writeln!(out, "{}", writer.waiting()).map_err(|error| error.to_string())?;
            out.flush().map_err(|error| error.to_string())?;
            launched.set(Some(writer.command().harness.caps().harness));
            let (reply, cost) = writer.write(&prompt);
            writeln!(out, "{cost}").map_err(|error| error.to_string())?;
            out.flush().map_err(|error| error.to_string())?;
            let raw = reply?;
            brief.recheck_after()?;
            let mut evidence = pinned.evidence.clone();
            evidence.brief = brief.viewer_notice();
            Ok(Written {
                raw,
                evidence: Some(evidence),
            })
        },
        |checked| {
            let moved = pinned.recheck_after_spend()?;
            player
                .borrow_mut()
                .take()
                .ok_or("Neovim player unavailable after the probe")?
                .play(checked, &pinned.viewer_notices(moved))
        },
    )
    .map_err(|error| match (error, launched.get()) {
        (TourError::Failed(message), Some(harness)) if !message.contains("A charge may apply") => {
            TourError::Failed(format!(
                "Tour from {harness} failed during validation or playback: {message}. A charge may apply"
            ))
        }
        (error, _) => error,
    })
}
