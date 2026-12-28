mod player;
mod source;
pub(crate) mod store;
pub(crate) mod writer;

#[cfg(test)]
mod tests;

use ralph_core::tour::saved::ChatOrigin;
use ralph_core::tour::{self, CheckedBundle, Evidence};
use ralph_core::worker::WorkerId;
use std::cell::RefCell;
use std::io::{self, Write};
use std::path::Path;

const PLANS: &str = "/tmp/ralph-plans";

#[derive(Debug)]
pub(crate) enum TourError {
    Cancelled,
    Failed(String),
}

impl std::error::Error for TourError {}

impl From<&str> for TourError {
    fn from(message: &str) -> Self {
        Self::Failed(message.into())
    }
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

fn finish_sentence(mut text: String) -> String {
    if !text.ends_with(['.', '!', '?']) {
        text.push('.');
    }
    text
}

pub(crate) fn closing_line(error: &TourError, worker: &WorkerId) -> String {
    match error {
        TourError::Failed(message) if message.contains("/diff worker") => error.to_string(),
        _ => {
            let message = finish_sentence(error.to_string());
            format!("{message} Use /diff worker {worker}.")
        }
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

pub(crate) struct Written {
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

pub(crate) struct Ready(player::Player);

pub(crate) fn ready() -> Result<Ready, String> {
    let player = player::probe()?;
    check_version(&player.version)?;
    Ok(Ready(player))
}

impl Ready {
    pub(crate) fn play(
        self,
        checked: &CheckedBundle,
        notices: &[String],
        status: &store::Publication,
    ) -> Result<(), String> {
        self.0.play(checked, notices, status)
    }
}

pub(crate) struct Gathered {
    pinned: source::Pinned,
    key: String,
}

pub(crate) struct Draft {
    brief: source::Brief,
    pub(crate) writer: writer::Writer,
    prompt: String,
}

type Sent = (Result<String, TourError>, String);

impl Gathered {
    pub(crate) fn capture(
        store: &Path,
        cwd: &Path,
        worker: &WorkerId,
        out: &mut dyn Write,
    ) -> Result<Self, String> {
        let mut pinned = source::capture(store, cwd, worker)?;
        pinned.write_skips(out)?;
        let key = pinned.ticket()?.key;
        source::gather_logs(&mut pinned, Path::new(PLANS), &key)?;
        Ok(Self { pinned, key })
    }

    pub(crate) fn draft(&self, store: &Path, worker: &WorkerId) -> Result<Draft, String> {
        let (_, title, body) = source::ticket(&self.pinned)?;
        let mut brief = source::brief(Path::new(PLANS), &self.key)?;
        let writer = writer::Writer::prepare(store, worker)?;
        brief.recheck_before()?;
        let prompt = source::prompt(&title, &body, &self.pinned, &brief)?;
        self.pinned.recheck()?;
        Ok(Draft {
            brief,
            writer,
            prompt,
        })
    }

    pub(crate) fn generate<R: Into<Written>>(
        &self,
        write: impl FnOnce(&str) -> Result<R, TourError>,
    ) -> Result<CheckedBundle, TourError> {
        generate(&self.pinned.evidence, Some(&self.key), write)
    }

    pub(crate) fn notices(&self) -> Result<Vec<String>, String> {
        let moved = self.pinned.recheck_after_spend()?;
        Ok(self.pinned.viewer_notices(moved))
    }
}

impl Draft {
    pub(crate) fn write(
        self,
        gathered: &Gathered,
        send: impl FnOnce(writer::Writer, &str) -> Sent,
        spent: impl FnOnce(String) -> Result<(), String>,
    ) -> Result<Written, TourError> {
        let mut brief = self.brief;
        let (reply, cost) = send(self.writer, &self.prompt);
        spent(cost)?;
        let raw = reply?;
        brief.recheck_after()?;
        let mut evidence = gathered.pinned.evidence.clone();
        evidence.brief = brief.viewer_notice();
        Ok(Written {
            raw,
            evidence: Some(evidence),
        })
    }
}

fn generate<R: Into<Written>>(
    evidence: &Evidence,
    ticket: Option<&str>,
    write: impl FnOnce(&str) -> Result<R, TourError>,
) -> Result<CheckedBundle, TourError> {
    let ticket = ticket
        .filter(|ticket| !ticket.trim().is_empty())
        .ok_or_else(|| "Worker has no ticket".to_owned())?;
    let written = write(ticket)?.into();
    Ok(
        tour::check(&written.raw, written.evidence.as_ref().unwrap_or(evidence))
            .map_err(|error| error.to_string())?,
    )
}

fn run_with<R: Into<Written>>(
    evidence: &Evidence,
    ticket: Option<&str>,
    probe: impl FnOnce() -> Result<String, String>,
    write: impl FnOnce(&str) -> Result<R, TourError>,
    play: impl FnOnce(&CheckedBundle) -> Result<(), TourError>,
) -> Result<(), TourError> {
    check_version(&probe()?)?;
    play(&generate(evidence, ticket, write)?)
}

pub(crate) fn charged(error: TourError, harness: &str) -> TourError {
    match error {
        TourError::Failed(message) if !message.contains("A charge may apply") => {
            let message = finish_sentence(message);
            TourError::Failed(format!(
                "Tour from {harness} failed during validation or playback: {message} A charge may apply."
            ))
        }
        error => error,
    }
}

pub(super) fn run(
    store: &Path,
    cwd: &Path,
    worker: &WorkerId,
    out: &mut dyn Write,
    origin: ChatOrigin,
) -> io::Result<()> {
    if let Err(error) = run_local(store, cwd, worker, out, origin) {
        writeln!(out, "{}", closing_line(&error, worker))?;
    }
    out.flush()
}

fn say(out: &mut dyn Write, line: &str) -> Result<(), String> {
    writeln!(out, "{line}")
        .and_then(|()| out.flush())
        .map_err(|error| error.to_string())
}

fn local_reply(cancel: &ralph_core::cancel::CancelToken, (reply, cost): Sent) -> Sent {
    if reply.is_err() && cancel.is_cancelled() {
        (Err(TourError::Cancelled), cost)
    } else {
        (reply, cost)
    }
}

fn run_local(
    store: &Path,
    cwd: &Path,
    worker: &WorkerId,
    out: &mut dyn Write,
    origin: ChatOrigin,
) -> Result<(), TourError> {
    let gathered = Gathered::capture(store, cwd, worker, out)?;
    let player = ready()?;
    say(out, store::RETENTION)?;
    let recording = store::Recording::prepare(
        store::Store::new(&ralph_server::config::config_dir()),
        worker,
        origin,
    )?;
    let draft = gathered.draft(store, worker)?;
    say(out, &draft.writer.waiting())?;
    let harness = draft.writer.identity().harness;
    let cancel = ralph_core::cancel::CancelToken::default();
    let _armed = crate::signal::arm(&cancel);
    let cost = RefCell::new(None);
    let version = player.0.version.clone();
    let result = run_with(
        &gathered.pinned.evidence,
        Some(&gathered.key),
        || Ok(version),
        |_| {
            draft.write(
                &gathered,
                |writer, prompt| {
                    local_reply(
                        &cancel,
                        writer.write_until(
                            prompt,
                            &cancel,
                            crate::memory_pass::text::invoke_tour_text,
                        ),
                    )
                },
                |usage| {
                    cost.replace(Some(usage));
                    Ok(())
                },
            )
        },
        |checked| {
            let notices = gathered.notices()?;
            recording.finish(
                checked,
                &notices,
                |status| {
                    let _ = say(out, &status.message());
                    if let Some(usage) = cost.take() {
                        let _ = say(out, &usage);
                    }
                },
                |status| {
                    if cancel.is_cancelled() {
                        return Err(TourError::Cancelled);
                    }
                    Ok(player.play(checked, &notices, status)?)
                },
            )
        },
    );
    if let Some(usage) = cost.take() {
        say(out, &usage)?;
    }
    result.map_err(|e| charged(e, harness))
}

use ralph_core::tour::command::{TourCommand, USAGE};
use ralph_core::tour::saved::TourId;

pub(super) fn replay(bundle: &CheckedBundle, notices: &[String], id: TourId) -> Result<(), String> {
    ready()?.play(bundle, notices, &store::Publication::Saved(id))
}

pub(super) fn manage(
    command: &TourCommand,
    config: &Path,
    width: usize,
    play: impl FnOnce(&CheckedBundle, &[String], TourId) -> Result<(), String>,
) -> String {
    let store = store::Store::new(config);
    match command {
        TourCommand::List(filter) => store
            .list(width, filter)
            .unwrap_or_else(|e| format!("Cannot list saved tours: {e}")),
        TourCommand::Open(id) => match store.open(*id) {
            Ok((bundle, notices)) => play(&bundle, &notices, *id)
                .err()
                .map(|e| format!("Cannot play tour: {e}. Reopen with /tour open {id}"))
                .unwrap_or_default(),
            Err(e) => format!("Cannot open tour {id}: {e}"),
        },
        TourCommand::Delete(id) => match store.delete(*id) {
            Ok(()) => format!("Deleted local tour {id}"),
            Err(e) => format!("Cannot finish deleting tour {id}: {e}"),
        },
        TourCommand::Usage(Some(id)) => {
            format!("To delete this local copy, run /tour delete {id} --yes")
        }
        TourCommand::Usage(None) | TourCommand::Worker(_) => USAGE.into(),
    }
}
