use super::ask::Wire;
use super::clients::write_frame;
use super::liveness::{Contact, HoldProbe};
use super::Host;
use crate::chat::tour::writer::Identity;
use crate::chat::tour::{charged, Gathered, TourError};
use crate::memory_pass::text::invoke_tour_text;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_process::SessionKey;
use ralph_core::serve_remote::chunk_utf8;
use ralph_core::worker::WorkerId;
use ralph_server::chat::serve_proto::{ServerMsg, TourEnding};
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

const POLL: Duration = Duration::from_millis(50);

#[derive(Default)]
pub(super) struct Tours(AtomicUsize);

pub(super) struct Seat<'a>(&'a Tours);

impl Tours {
    pub(super) fn enter(&self) -> Seat<'_> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Seat(self)
    }

    pub(super) fn running(&self) -> bool {
        self.0.load(Ordering::SeqCst) > 0
    }
}

impl Drop for Seat<'_> {
    fn drop(&mut self) {
        self.0 .0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Clone, Copy)]
enum Stop {
    Client,
    Shutdown,
}

fn watched<T: Send>(
    host: &Host,
    wire: &mut Wire<'_>,
    cancel: &CancelToken,
    work: impl FnOnce() -> T + Send,
) -> io::Result<(T, Option<Stop>)> {
    let shutdown = || host.draining().then_some(Stop::Shutdown);
    let mut stop = None;
    let mut probe = HoldProbe::new(wire.timeout);
    thread::scope(|scope| {
        let work = thread::Builder::new().spawn_scoped(scope, work)?;
        while !work.is_finished() {
            if !matches!(stop, Some(Stop::Client)) {
                stop = stop.or_else(shutdown);
                if probe.check(wire) != Contact::Up {
                    stop = Some(Stop::Client);
                }
            }
            if stop.is_some() {
                cancel.cancel();
            }
            thread::sleep(POLL);
        }
        let done = work
            .join()
            .map_err(|_| io::Error::other("the tour failed with an internal error"))?;
        Ok((done, stop.or_else(shutdown)))
    })
}

fn failed(error: TourError, usage: Option<String>) -> ServerMsg {
    ServerMsg::TourStopped(match (error, usage) {
        (TourError::Failed(message), usage) => TourEnding::Failed { message, usage },
        (TourError::Cancelled, Some(usage)) => TourEnding::CancelledAfterWriter { usage },
        (TourError::Cancelled, None) => TourEnding::CancelledBeforeWriter,
    })
}

struct Story {
    bundle: String,
    notices: Vec<String>,
}

fn staged<P: Send>(
    host: &Host,
    wire: &mut Wire<'_>,
    prepare: impl FnOnce(&mut Vec<u8>) -> Result<(Identity, P), String> + Send,
    write: impl FnOnce(P, &CancelToken, &mut Option<String>) -> Result<Story, TourError> + Send,
) -> io::Result<ServerMsg> {
    let cancel = CancelToken::default();
    let mut skips = Vec::new();
    let (prepared, stop) = watched(host, wire, &cancel, || prepare(&mut skips))?;
    if stop.is_some() {
        return Ok(failed(TourError::Cancelled, None));
    }
    for line in String::from_utf8_lossy(&skips).lines() {
        let text = line.to_owned();
        write_frame(wire.writer, wire.id, &ServerMsg::Notice { text })?;
    }
    let (identity, prepared) = match prepared {
        Ok(prepared) => prepared,
        Err(message) => return Ok(failed(TourError::Failed(message), None)),
    };
    let started = ServerMsg::TourStarted {
        harness: identity.harness.into(),
        model: identity.model,
        tools: identity.tools,
    };
    write_frame(wire.writer, wire.id, &started)?;
    let mut usage = None;
    let (written, stop) = watched(host, wire, &cancel, || {
        if host.draining() {
            return Err(TourError::Cancelled);
        }
        write(prepared, &cancel, &mut usage)
    })?;
    match (written, stop) {
        (_, Some(Stop::Client)) | (Err(_), Some(Stop::Shutdown)) => {
            Ok(failed(TourError::Cancelled, usage))
        }
        (Ok(Story { bundle, notices }), _) => {
            for chunk in chunk_utf8(&bundle) {
                write_frame(wire.writer, wire.id, &ServerMsg::BlobChunk(chunk))?;
            }
            Ok(ServerMsg::TourDone {
                usage: usage.unwrap_or_default(),
                notices,
            })
        }
        (Err(error), None) => Ok(failed(charged(error, identity.harness), usage)),
    }
}

pub(super) fn run_tour(
    host: &Host,
    key: &SessionKey,
    worker: &WorkerId,
    wire: &mut Wire<'_>,
) -> io::Result<ServerMsg> {
    let Some(open) = host.sessions.get(key) else {
        return Ok(ServerMsg::Error {
            message: format!("{key} is not open"),
        });
    };
    let (store, cwd) = (open.store.clone(), open.cwd.clone());
    drop(open);
    staged(
        host,
        wire,
        |skips| {
            let gathered = Gathered::capture(&store, &cwd, worker, skips)?;
            let draft = gathered.draft(&store, worker)?;
            Ok((draft.writer.identity(), (gathered, draft)))
        },
        |(gathered, draft), cancel, usage| {
            let checked = gathered.generate(|_| {
                draft.write(
                    &gathered,
                    |writer, prompt| writer.write_until(prompt, cancel, invoke_tour_text),
                    |cost| {
                        *usage = Some(cost);
                        Ok(())
                    },
                )
            })?;
            Ok(Story {
                bundle: checked.encode(),
                notices: gathered.notices()?,
            })
        },
    )
}

#[cfg(test)]
mod tests;
