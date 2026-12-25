use super::ask::Wire;
use super::clients::write_frame;
use super::liveness::{Contact, HoldProbe};
use super::Host;
use crate::chat::tour::{charged, Gathered, TourError};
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

fn watched<T: Send>(
    host: &Host,
    wire: &mut Wire<'_>,
    cancel: &CancelToken,
    work: impl FnOnce() -> T + Send,
) -> io::Result<T> {
    let mut probe = HoldProbe::new(wire.timeout);
    thread::scope(|scope| {
        let work = thread::Builder::new().spawn_scoped(scope, work)?;
        while !work.is_finished() {
            if !cancel.is_cancelled() && (host.draining() || probe.check(wire) != Contact::Up) {
                cancel.cancel();
            }
            thread::sleep(POLL);
        }
        work.join()
            .map_err(|_| io::Error::other("the tour failed with an internal error"))
    })
}

fn failed(error: TourError, usage: Option<String>) -> ServerMsg {
    ServerMsg::TourStopped(match (error, usage) {
        (TourError::Failed(message), usage) => TourEnding::Failed { message, usage },
        (TourError::Cancelled, Some(usage)) => TourEnding::CancelledAfterWriter { usage },
        (TourError::Cancelled, None) => TourEnding::CancelledBeforeWriter,
    })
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
    let cancel = CancelToken::default();
    let mut skips = Vec::new();
    let prepared = watched(host, wire, &cancel, || {
        let gathered = Gathered::capture(&store, &cwd, worker, &mut skips)?;
        let draft = gathered.draft(&store, worker)?;
        Ok::<_, String>((gathered, draft))
    })?;
    if cancel.is_cancelled() {
        return Ok(failed(TourError::Cancelled, None));
    }
    for line in String::from_utf8_lossy(&skips).lines() {
        let text = line.to_owned();
        write_frame(wire.writer, wire.id, &ServerMsg::Notice { text })?;
    }
    let (gathered, draft) = match prepared {
        Ok(prepared) => prepared,
        Err(message) => return Ok(failed(TourError::Failed(message), None)),
    };
    let identity = draft.writer.identity();
    let started = ServerMsg::TourStarted {
        harness: identity.harness.into(),
        model: identity.model,
        tools: identity.tools,
    };
    write_frame(wire.writer, wire.id, &started)?;
    let mut usage = None;
    let written = watched(host, wire, &cancel, || {
        let checked = gathered.generate(|_| {
            draft.write(
                &gathered,
                |writer, prompt| writer.write_until(prompt, &cancel),
                |cost| {
                    usage = Some(cost);
                    Ok(())
                },
            )
        })?;
        Ok((checked.encode(), gathered.notices()?))
    })?;
    if cancel.is_cancelled() {
        return Ok(failed(TourError::Cancelled, usage));
    }
    match written {
        Ok((bundle, notices)) => {
            for chunk in chunk_utf8(&bundle) {
                write_frame(wire.writer, wire.id, &ServerMsg::BlobChunk(chunk))?;
            }
            Ok(ServerMsg::TourDone {
                usage: usage.unwrap_or_default(),
                notices,
            })
        }
        Err(error) => Ok(failed(charged(error, identity.harness), usage)),
    }
}
