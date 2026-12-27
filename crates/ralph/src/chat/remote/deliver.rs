use super::catch_up::Missed;
use super::idle::lock;
use super::liveness::{reconnect, send_ping};
use super::{
    after_reconnect, handle, read_push, settle, show, watch, AfterReconnect, Dialed, Flow, Loss,
    Reattach, RemoteSession, NOT_SENT,
};
use crate::chat::pane::{Inbound, Panel};
use crate::chat::tour::store::{Publication, Recording, Store, RETENTION};
use crate::chat::tour::writer::waiting_line;
use crate::chat::tour::{self, charged, closing_line, TourError};
use crate::signal;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_pane::{BusyText, Event, HoldWait};
use ralph_core::chat_runs::Lands;
use ralph_core::program_resume::Departure;
use ralph_core::serve_hold_seat::{HoldId, ResumeNumber};
use ralph_core::serve_remote::BlobChunk;
use ralph_core::tour::saved::ChatOrigin;
use ralph_core::tour::CheckedBundle;
use ralph_core::worker::WorkerId;
use ralph_server::chat::port::SessionPort;
use ralph_server::chat::serve_proto::{ClientMsg, ServerMsg, TourEnding, TurnCursor};
use std::error::Error;
use std::time::Instant;

const MAX_TOUR_BYTES: usize = 8 * 1024 * 1024;

pub(super) struct Lost {
    pub(super) request: u64,
    pub(super) from: TurnCursor,
    pub(super) hold: Option<HoldId>,
    pub(super) resumes: ResumeNumber,
    pub(super) cancel: CancelToken,
    pub(super) gives_back: bool,
}

pub(super) type Reconnected = (Reattach, Vec<Missed>);

pub(super) fn deliver(
    remote: &RemoteSession,
    line: &str,
) -> Result<Option<Departure>, Box<dyn Error>> {
    let mut resent = false;
    remote.prepared.take();
    remote.lost.take();
    loop {
        let error = match settle(remote, remote.typing.noted(handle(remote, line), line)) {
            Ok(flow) => return Ok(flow.departure()),
            Err(error) => error,
        };
        let Some(&seen) = error.downcast_ref::<Loss>() else {
            return Err(error);
        };
        let (reattach, missed) = match reconnect(remote)? {
            Dialed::Up(up) => up,
            Dialed::UserQuit => return Ok(Some(Departure::UserQuit)),
            Dialed::Terminated => return Ok(Some(Departure::Restart)),
        };
        let loss = if resent { Loss::Unanswered } else { seen };
        let after = match remote.typing.queued.get() {
            true => AfterReconnect::NotResent,
            false => after_reconnect(loss, reattach),
        };
        let lost = remote.lost.take().filter(|_| loss == Loss::Unanswered);
        if let (Some(lost), Reattach::Restored) = (lost, reattach) {
            remote.report(&missed);
            let gives_back = lost.gives_back;
            let flow = watch::watch(remote, Some(lost))?;
            if remote.unanswered.take() {
                remote.shown.term.unanswered();
                if gives_back {
                    remote.prefill.replace(Some(line.to_string()));
                }
            }
            return Ok(flow.departure());
        }
        remote.printer.line(&match (after, loss) {
            (AfterReconnect::Resend, _) => "reconnected",
            (AfterReconnect::NotResent, Loss::Unsent) => NOT_SENT,
            (AfterReconnect::NotResent, Loss::Unanswered) => watch::REPLY_LOST,
        });
        remote.report(&missed);
        if after == AfterReconnect::NotResent {
            if loss == Loss::Unsent {
                remote.typing.give_back(line);
            }
            return Ok(None);
        }
        resent = true;
    }
}

enum TourEnd {
    Exit,
    Lost,
    Refused(String),
    Stopped(TourEnding),
    Done {
        harness: String,
        bundle: String,
        usage: String,
        notices: Vec<String>,
    },
}

fn read_tour(remote: &RemoteSession, cancel: &CancelToken) -> Result<TourEnd, Box<dyn Error>> {
    let mut last_ping = Instant::now();
    let mut stopping = false;
    let mut harness = String::new();
    let mut bundle = String::new();
    loop {
        let read = remote.read_frame_with_tick(None, signal::is_terminated, || {
            let mut wire = lock(&remote.stream);
            if wire.liveness.ping_due(last_ping.elapsed()) {
                last_ping = Instant::now();
                let _ = send_ping(&mut wire);
            }
            drop(wire);
            if cancel.is_cancelled() && !stopping {
                stopping = true;
                let _ = remote.write(&ClientMsg::HoldEnd);
            }
        })?;
        let Some(msg) = read else {
            return Ok(TourEnd::Exit);
        };
        if let Some(push) = read_push(&msg) {
            show(&remote.alert, push);
            continue;
        }
        match msg {
            ServerMsg::Notice { text } => remote.say(Lands::Output, &text),
            ServerMsg::TourStarted {
                harness: writer,
                model,
                tools,
            } => {
                remote.say(Lands::Output, &waiting_line(&writer, &model, tools));
                harness = writer;
            }
            ServerMsg::BlobChunk(BlobChunk::Utf8(part))
                if bundle.len() + part.len() <= MAX_TOUR_BYTES =>
            {
                bundle.push_str(&part);
            }
            ServerMsg::TourDone { usage, notices } => {
                return Ok(TourEnd::Done {
                    harness,
                    bundle,
                    usage,
                    notices,
                })
            }
            ServerMsg::TourStopped(ending) => return Ok(TourEnd::Stopped(ending)),
            ServerMsg::Error { message } => return Ok(TourEnd::Refused(message)),
            _ => return Ok(TourEnd::Lost),
        }
    }
}

fn request_tour<P>(
    remote: &RemoteSession,
    worker: &WorkerId,
    cancel: &CancelToken,
    ready: impl FnOnce() -> Result<P, String>,
) -> Result<(P, TourEnd), TourError> {
    let link = remote.typing.link.as_ref();
    let _sign = link.map(|panel| panel.show_busy(BusyText::writing_tour()));
    let player = ready()?;
    let request = ClientMsg::Tour {
        thread: remote.attached.borrow().clone(),
        worker: worker.clone(),
    };
    if remote.write(&request).is_err() {
        lock(&remote.stream).mark_dead();
        return Err(TourError::Failed(
            "the connection to ralph serve ended before the request was sent.".into(),
        ));
    }
    let end = read_tour(remote, cancel).unwrap_or(TourEnd::Lost);
    Ok((player, end))
}

pub(super) fn tour_with<P>(
    remote: &RemoteSession,
    worker: &WorkerId,
    cancel: &CancelToken,
    ready: impl FnOnce() -> Result<(P, std::path::PathBuf), String>,
    play: impl FnOnce((P, &Publication), &CheckedBundle, &[String]) -> Result<(), String>,
) -> Result<Flow, Box<dyn Error>> {
    let fail = |error: TourError| {
        remote.printer.line(&closing_line(&error, worker));
        Ok(Flow::Continue)
    };
    let prepare = || {
        let (player, config) = ready()?;
        let origin = lock(&remote.stream)
            .meta
            .as_ref()
            .and_then(|meta| {
                let thread = match remote.attached.borrow().as_ref() {
                    Some(name) => {
                        Some(ralph_core::chat_thread::ThreadId::parse(&name.to_string()).ok()?)
                    }
                    None => None,
                };
                Some(ChatOrigin::connected(
                    &remote.target,
                    meta.store_key.clone(),
                    thread,
                ))
            })
            .unwrap_or(ChatOrigin::Unavailable);
        Ok((
            player,
            Recording::prepare(Store::new(&config), worker, origin)?,
        ))
    };
    let ((player, recording), end) = match request_tour(remote, worker, cancel, prepare) {
        Ok(answered) => answered,
        Err(error) => return fail(error),
    };
    match end {
        TourEnd::Exit => Ok(Flow::Exit),
        TourEnd::Lost => {
            lock(&remote.stream).mark_dead();
            remote.end_session();
            remote.printer.line(&format!(
                "Tour lost: the connection to ralph serve ended. A charge may apply. The tour was not sent again. Use /diff worker {worker}."
            ));
            Ok(Flow::Continue)
        }
        TourEnd::Refused(message) => fail(TourError::Failed(message)),
        TourEnd::Stopped(TourEnding::Failed { message, usage }) => {
            if let Some(usage) = usage {
                remote.say(Lands::Output, &usage);
            }
            fail(TourError::Failed(message))
        }
        TourEnd::Stopped(TourEnding::CancelledBeforeWriter) => {
            remote.printer.line(&format!(
                "Tour cancelled before the writer started. No charge applies. Use /diff worker {worker}."
            ));
            Ok(Flow::Continue)
        }
        TourEnd::Stopped(TourEnding::CancelledAfterWriter { usage }) => {
            remote.say(Lands::Output, &usage);
            fail(TourError::Cancelled)
        }
        TourEnd::Done {
            harness,
            bundle,
            usage,
            notices,
        } => {
            let mut reported = false;
            let result = CheckedBundle::decode(&bundle)
                .map_err(|error| TourError::Failed(error.to_string()))
                .and_then(|checked| {
                    recording.finish(
                        &checked,
                        &notices,
                        |status| {
                            remote.printer.line(&status.message());
                            remote.say(Lands::Output, &usage);
                            reported = true;
                        },
                        |status| {
                            if cancel.is_cancelled() {
                                return Err(TourError::Cancelled);
                            }
                            play((player, status), &checked, &notices).map_err(TourError::Failed)
                        },
                    )
                });
            if !reported {
                remote.say(Lands::Output, &usage);
            }
            result.map_or_else(
                |error| fail(charged(error, &harness)),
                |()| Ok(Flow::Continue),
            )
        }
    }
}

struct PaneStop<'a>(Option<&'a Panel>);

impl<'a> PaneStop<'a> {
    fn offer(link: Option<&'a Panel>, cancel: &CancelToken) -> Self {
        if let Some(link) = link {
            let _ = link.to.send(Inbound::HoldStarted(
                cancel.clone(),
                HoldWait::Tour {
                    since: Instant::now(),
                },
            ));
        }
        Self(link)
    }
}

impl Drop for PaneStop<'_> {
    fn drop(&mut self) {
        if let Some(link) = self.0 {
            let _ = link.to.send(Inbound::Event(Event::HoldEnded));
        }
    }
}

pub(super) fn run_tour(remote: &RemoteSession, worker: &WorkerId) -> Result<Flow, Box<dyn Error>> {
    let cancel = CancelToken::default();
    let _armed = signal::arm(&cancel);
    let _pane = PaneStop::offer(remote.typing.link.as_ref(), &cancel);
    tour_with(
        remote,
        worker,
        &cancel,
        || {
            let player = tour::ready()?;
            remote.printer.line(&RETENTION);
            Ok((player, ralph_server::config::config_dir()))
        },
        |(player, status), checked, notices| player.play(checked, notices, status),
    )
}
