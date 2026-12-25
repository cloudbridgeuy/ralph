use super::answer::answer_permission;
use super::ask::{ask_proposed, ask_rebound, asking, asks_after, send, TracedReader, Wire};
use super::blocked::standing_reply;
use super::clients::{reported, write_frame, LoggedOutlet, Writer, NOT_ATTACHED};
use super::close::{close_thread, settle_thread, Settlement};
use super::command::{command, Caller};
use super::diff::run_diff;
use super::files::{run_attachment, run_read_image, run_view, UploadState};
use super::follow::follow;
use super::gate::Admitted;
use super::held::{held_asks, held_reach, reply_then, reshow};
use super::hold::{hold, resume};
use super::inbox::read_inbox;
use super::liveness::{greet_reply, handle_replay};
use super::open::{attach, chat_ask, OpenSession};
use super::recording::{end_turn, watch};
use super::remote_ops;
use super::send_it::{run, Shown};
use super::sink::SocketSink;
use super::tour::run_tour;
use super::turn_end::finish;
use super::{drive, step, Host, POISONED};
use crate::chat::thread::ServeLive;
use action::{classify, closes_on_error, Action, InboxMode};
use ralph_core::chat_pair::{PairFacts, PairRole};
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_send_it::SendItCommand;
use ralph_core::chat_socket::MAX_FRAME_BYTES;
use ralph_core::chat_switch::SwitchRequest;
use ralph_core::chat_thread::{config_root, Accepts, ThreadId, ThreadRef};
use ralph_core::chat_thread_cmd::ThreadOp;
#[cfg(test)]
use ralph_core::serve_close::Consent;
use ralph_core::serve_log::{
    Activity, Arrival, ClientEvent, ClientNo, CutReason, Failure, Presence, Scope, ServeEvent,
    Transport, WRITE_TIMEOUT,
};
use ralph_core::serve_remote::{version_mismatch_server, FrameError};
use ralph_core::serve_supervisor::{Effect, Input, Supervisor};
use ralph_server::chat::send_it::Screen;
use ralph_server::chat::serve_proto::{
    decode_frame, hello_reply_with_identity, AttachmentMsg, ClientMsg, EventSeq, SendTarget,
    ServeId, ServerMsg, SessionMeta, StageForm, WatchMode, BAR_ID,
};
use ralph_server::chat::serve_stream::ServeStream;
use ralph_server::chat::session::PeerUid;
use ralph_server::chat::thread::find;
use ralph_server::chat::turn::TurnOutcome;
use ralph_server::chat::workers_remote::RemoteStatus;
use std::error::Error;
use std::io::{BufRead, BufReader, Read};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use thread::thread;

pub(super) const HOLD_MOVED: &str = "the hold moved to another connection";
pub(super) const TURN_PANICKED: &str =
    "the turn failed with an internal error; the session is free";
const STOPPED_MID_TURN: &str = "ralph serve stopped during this turn. Not sent again.";
const READ_TIMEOUT: Duration = Duration::from_secs(30);

struct Link<'a> {
    wire: Wire<'a>,
    shown: &'a mut Shown,
    peer: PeerUid,
}

fn ignore_closed_socket(result: std::io::Result<()>) -> std::io::Result<()> {
    result.or_else(|error| match error.kind() {
        std::io::ErrorKind::InvalidInput => Ok(()),
        _ => Err(error),
    })
}

pub(super) fn handle(Admitted { stream, peer }: Admitted, host: &Host) -> std::io::Result<()> {
    ignore_closed_socket(stream.set_read_timeout(Some(READ_TIMEOUT)))?;
    ignore_closed_socket(stream.set_write_timeout(Some(WRITE_TIMEOUT)))?;
    let reader = BufReader::new(stream.try_clone()?);
    let number = host.clients.allocate();
    let outlet = Arc::new(Mutex::new(LoggedOutlet::new(
        stream,
        &host.clients,
        host.log,
        number,
    )));
    let writer: Writer = outlet.clone();
    let mut client = None;
    let reader = TracedReader {
        reader,
        log: host.log,
        number,
    };
    let result = converse(reader, &writer, host, &mut client, peer);
    let cut = outlet.lock().unwrap_or_else(|e| e.into_inner()).finish();
    let seat = host.clients.log_seat(number);
    if client.is_some() {
        host.clients.detach(number);
    }
    if let Err(error) = result {
        if reported(&error) {
            return Ok(());
        }
        let Some(reason) = CutReason::peer(error.kind()) else {
            return Err(error);
        };
        if cut.is_none() {
            host.log.client(number, ClientEvent::Cut(seat, reason));
        }
    } else if let (Some(presence), None) = (client, cut) {
        for event in presence.finish(host.log.detail()) {
            host.log.client(number, event);
        }
    }
    Ok(())
}

fn converse(
    mut reader: TracedReader,
    writer: &Writer,
    host: &Host,
    client: &mut Option<Presence>,
    peer: PeerUid,
) -> std::io::Result<()> {
    let number = reader.number;
    let mut greeted = false;
    let mut shown = Shown::default();
    let remote = RemoteStatus::default();
    let mut attached = SessionKey::Main;
    let mut upload: Option<UploadState> = None;
    while let Some(line) = read_frame(&mut reader)? {
        let frame = decode_frame::<ClientMsg>(line.trim_end());
        super::log::observe_frame(Some((host.log, number)), &frame);
        let decoded = frame.is_ok();
        let id = frame.as_ref().map_or(0, |envelope| envelope.id);
        let action = classify(
            greeted,
            frame
                .map(|envelope| envelope.body)
                .map_err(|error| match error {
                    FrameError::VersionMismatch { got, expected } => {
                        version_mismatch_server(got, expected)
                    }
                    other => other.to_string(),
                }),
        );
        let closes = closes_on_error(&action);
        let connected = client.as_ref().map(|_| number);
        let pairing = match &action {
            Action::Pair(seat) => Some((seat.role, None)),
            Action::Claim(seat, pane) => Some((seat.role, Some(*pane))),
            _ => None,
        };
        if let Some(presence) = client.as_mut() {
            let activity = match &action {
                Action::Hello(_)
                | Action::Pair(_)
                | Action::Claim(..)
                | Action::Ignore
                | Action::Refuse(_) => None,
                Action::Pairs => Some(Activity::Discover),
                Action::Replay { serve_id, .. } if *serve_id == host.serve_id() => {
                    Some(Activity::Replay)
                }
                _ => Some(Activity::Act),
            };
            if let Some(event) = activity.and_then(|activity| presence.observe(activity)) {
                host.log.client(number, event);
            }
        }
        let mut after = Vec::new();
        let reach = held_reach(&action, |target| {
            resolve_target(&host.store_dir, target, &attached).ok()
        });
        let _touring = matches!(action, Action::Tour { .. }).then(|| host.tours.enter());
        let reply = match action {
            Action::Shutdown => {
                host.stop.store(true, Ordering::SeqCst);
                return Ok(());
            }
            Action::Ignore => continue,
            Action::Refuse(message) => ServerMsg::Error { message },
            Action::Hello(proto) => match step(
                &host.supervisor,
                &config_root(&host.store_dir),
                Input::Hello { proto },
            ) {
                Ok(effects) => answer_with(
                    &effects,
                    remote_ops::session_meta(host),
                    host.serve_id(),
                    host.clients.head_seq(),
                ),
                Err(message) => ServerMsg::Error { message },
            },
            Action::Ping(token) => ServerMsg::Pong { token },
            Action::Replay { serve_id, after } => handle_replay(host, writer, id, serve_id, after)?,
            Action::Send { target, text } => {
                match resolve_target(&host.store_dir, &target, &attached) {
                    Ok(key) => {
                        let mut wire = Wire {
                            id,
                            reader: &mut reader,
                            writer,
                            timeout: host.liveness.timeout,
                        };
                        let (reply, effects) = send(host, &key, &text, &mut wire);
                        after = effects;
                        reply
                    }
                    Err(message) => {
                        host.log
                            .emit(Scope::Client(ClientNo(number)), ServeEvent::TurnRejected);
                        ServerMsg::Error { message }
                    }
                }
            }
            Action::Inbox { thread, line, mode } => {
                match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                    Ok(key) => {
                        let mut wire = Wire {
                            id,
                            reader: &mut reader,
                            writer,
                            timeout: host.liveness.timeout,
                        };
                        let (reply, effects) = match mode {
                            InboxMode::Read => {
                                slot(host, &key, |key| read_inbox(host, key, &line, &mut wire))
                            }
                            InboxMode::Hold => hold(host, &key, &line, false, &mut wire),
                            InboxMode::Progress => hold(host, &key, &line, true, &mut wire),
                        };
                        after = effects;
                        reply
                    }
                    Err(message) => ServerMsg::Error { message },
                }
            }
            Action::HoldResume {
                thread,
                hold_id,
                number,
            } => match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                Ok(key) => {
                    let mut wire = Wire {
                        id,
                        reader: &mut reader,
                        writer,
                        timeout: host.liveness.timeout,
                    };
                    let (reply, effects) = resume(host, &key, (hold_id, number), &mut wire);
                    after = effects;
                    reply
                }
                Err(message) => ServerMsg::Error { message },
            },
            Action::SendIt {
                thread,
                command,
                width,
            } => match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                Ok(key) => {
                    let mut link = Link {
                        wire: Wire {
                            id,
                            reader: &mut reader,
                            writer,
                            timeout: host.liveness.timeout,
                        },
                        shown: &mut shown,
                        peer,
                    };
                    let (reply, effects) = send_it(host, &key, command, width, &mut link);
                    after = effects;
                    reply
                }
                Err(message) => ServerMsg::Error { message },
            },
            Action::Cancel(t) => on_session(host, t.as_ref(), &attached, |k| cancel(host, k)),
            Action::Status(t) | Action::Bar(t) => with_pair(
                on_session(host, t.as_ref(), &attached, |k| status(host, k)),
                connected.and_then(|cid| host.clients.pair_facts(cid)),
            ),
            Action::Pair(seat) => claimed(connected, |cid| host.clients.claim_pair(cid, seat)),
            Action::Claim(seat, pane) => {
                claimed(connected, |cid| host.clients.claim_pane(cid, seat, pane))
            }
            Action::Pairs => ServerMsg::Pairs {
                prompts: host.clients.prompts(),
            },
            followed @ (Action::Follow | Action::Rejoin(_)) => {
                let resume = match followed {
                    Action::Rejoin(mark) => Some(mark),
                    _ => None,
                };
                let mut wire = Wire {
                    id,
                    reader: &mut reader,
                    writer,
                    timeout: host.liveness.timeout,
                };
                let Some(reply) = follow(host, connected, &mut wire, resume)? else {
                    return Ok(());
                };
                reply
            }
            Action::Show(pair, screen, shows) => ServerMsg::Shown {
                outputs: host.clients.show(&pair, &screen, shows),
            },
            Action::Store(t) => on_session(host, t.as_ref(), &attached, |k| store(host, k)),
            Action::Standing => standing_reply(host, writer),
            Action::ThreadLive => thread_live_reply(host),
            Action::Stage { thread: t, form } => {
                on_session(host, t.as_ref(), &attached, |k| stage(host, k, form))
            }
            Action::Command {
                thread,
                line,
                width,
                links,
            } => match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                Ok(key) => {
                    let caller = Caller {
                        width,
                        links,
                        remote: &remote,
                    };
                    let (reply, effects) = command(host, &key, &line, &caller);
                    after = effects;
                    reply
                }
                Err(message) => ServerMsg::Error { message },
            },
            Action::Thread(op, consent) => thread(host, op, consent),
            Action::Close { name, auto } => match resolve_thread(&host.store_dir, &name) {
                Ok(name) => {
                    let (reply, effects) = close_thread(host, &name, auto);
                    after = effects;
                    attached = after_close(attached, &name, &reply);
                    if !matches!(reply, ServerMsg::Error { .. }) {
                        host.clients.clear_session(&SessionKey::Thread(name));
                    }
                    reply
                }
                Err(message) => ServerMsg::Error { message },
            },
            Action::Settle { name, id, consent } => match resolve_thread(&host.store_dir, &name) {
                Ok(name) => {
                    let closed = name.clone();
                    let (reply, effects) = settle_thread(host, Settlement { name, id, consent });
                    after = effects;
                    attached = after_close(attached, &closed, &reply);
                    if !matches!(reply, ServerMsg::Error { .. }) {
                        host.clients.clear_session(&SessionKey::Thread(closed));
                    }
                    reply
                }
                Err(message) => ServerMsg::Error { message },
            },
            Action::Answer(answer) => on_session(host, answer.thread.as_ref(), &attached, |k| {
                answer_permission(host, k, &answer, Some((host.log, number)))
            }),
            Action::Watch { thread, mode } => {
                match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                    Ok(key) => {
                        let mut wire = Wire {
                            id,
                            reader: &mut reader,
                            writer,
                            timeout: host.liveness.timeout,
                        };
                        let (reply, effects) = watch_turn(host, &key, mode, &mut wire)?;
                        after = effects;
                        reply
                    }
                    Err(message) => ServerMsg::Error { message },
                }
            }
            Action::Mute(op) => remote_ops::mute(&host.store_dir, op),
            Action::Recap(t) => {
                on_session(host, t.as_ref(), &attached, |k| remote_ops::recap(host, k))
            }
            Action::Reprint { thread: t, nth } => on_session(host, t.as_ref(), &attached, |k| {
                remote_ops::reprint(host, k, nth)
            }),
            Action::History { thread: t, op } => on_session(host, t.as_ref(), &attached, |k| {
                remote_ops::history(host, k, op)
            }),
            Action::Threads => remote_ops::threads(host),
            Action::Diff { thread: t, target } => try_session(host, t.as_ref(), &attached, |k| {
                run_diff(host, k, target, id, writer)
            })?,
            Action::Tour { thread: t, worker } => {
                let mut wire = Wire {
                    id,
                    reader: &mut reader,
                    writer,
                    timeout: host.liveness.timeout,
                };
                try_session(host, t.as_ref(), &attached, |k| {
                    run_tour(host, k, &worker, &mut wire)
                })?
            }
            Action::View { thread: t, path } => try_session(host, t.as_ref(), &attached, |k| {
                run_view(host, k, &path, id, writer)
            })?,
            Action::ReadImage { thread: t, path } => {
                try_session(host, t.as_ref(), &attached, |k| {
                    run_read_image(host, k, &path, id, writer)
                })?
            }
            Action::Attachment(msg) => {
                let target = match &msg {
                    AttachmentMsg::Begin { thread, .. } => {
                        resolve_session(&host.store_dir, thread.as_ref(), &attached).map(Some)
                    }
                    _ => Ok(None),
                };
                match target {
                    Ok(key) => run_attachment(host, key.as_ref(), &mut upload, msg),
                    Err(message) => {
                        upload = None;
                        ServerMsg::Error { message }
                    }
                }
            }
            Action::Attach(req) => {
                match resolve_attach(&host.store_dir, host.harness(), req.clone())
                    .and_then(|key| attach(host, &key, &req).map(|()| key))
                {
                    Ok(key) => {
                        host.log.emit(
                            Scope::Client(ClientNo(number)),
                            ServeEvent::Client(ClientEvent::AttachedTo(key.clone())),
                        );
                        attached = key;
                        if let Some(cid) = connected {
                            host.clients.set_session(cid, attached.clone());
                        }
                        ServerMsg::Done {
                            message: format!("attached to {attached}"),
                        }
                    }
                    Err(message) => ServerMsg::Error { message },
                }
            }
            Action::Steer(pair, to) => super::steer::reply(host, &pair, to),
        };
        if let ServerMsg::Error { message } = &reply {
            if decoded && (!greeted || pairing.is_some()) {
                let event = if greeted
                    && connected.is_some()
                    && matches!(pairing, Some((PairRole::Prompt, _)))
                    && message != NOT_ATTACHED
                {
                    ClientEvent::PairInUse
                } else {
                    ClientEvent::Refused
                };
                host.log.client(number, event);
            }
        } else if let (Some((role, pane)), Some(presence)) = (pairing, client.as_mut()) {
            let arrival = pane.map_or(Arrival::Joined, |pane| host.clients.pane_arrival(pane));
            if let Some(event) = presence.observe(Activity::Paired(role, arrival)) {
                host.log.client(number, event);
            }
        }
        let written = if matches!(reply, ServerMsg::Hello { .. }) && client.is_none() {
            greet_reply(host, writer, id, &reply, number).map(|_| {
                *client = Some(Presence::new(match reader.reader.get_ref() {
                    ServeStream::Unix(_) => Transport::Unix,
                    ServeStream::Tcp(_) => Transport::Tcp,
                }));
            })
        } else {
            reshow(&host.sessions, writer, reach, &reply)
                .and_then(|()| write_frame(writer, id, &reply))
        };
        reply_then(written, || {
            if drive(host, after).is_err() {
                host.log
                    .emit(Scope::Serve, ServeEvent::Failed(Failure::Close));
            }
        })?;
        if closes && matches!(reply, ServerMsg::Error { .. }) {
            return Ok(());
        }
        let was = std::mem::replace(&mut greeted, true);
        if let Some(timeout) = timeout_change(was, greeted) {
            ignore_closed_socket(reader.reader.get_ref().set_read_timeout(timeout))?;
        }
    }
    Ok(())
}

fn cancel(host: &Host, key: &SessionKey) -> ServerMsg {
    let result = step(
        &host.supervisor,
        &config_root(&host.store_dir),
        Input::Cancel(key.clone()),
    )
    .and_then(|effects| permit_open(&effects).map(|()| effects))
    .and_then(|effects| drive(host, effects).map_err(|e| e.to_string()));
    match result {
        Ok(()) => ServerMsg::Done {
            message: format!("cancelled {key}"),
        },
        Err(message) => ServerMsg::Error { message },
    }
}

fn status(host: &Host, key: &SessionKey) -> ServerMsg {
    host.sessions
        .get(key)
        .map(|open| open.status())
        .unwrap_or_else(|| ServerMsg::Error {
            message: format!("{key} is not open"),
        })
}

fn claimed(client: Option<u64>, claim: impl FnOnce(u64) -> Result<String, String>) -> ServerMsg {
    client
        .ok_or_else(|| "pair needs a greeted connection".to_string())
        .and_then(claim)
        .map_or_else(
            |message| ServerMsg::Error { message },
            |message| ServerMsg::Done { message },
        )
}

pub(super) fn push_bars(host: &Host) {
    for (writer, session, pair) in host.clients.prompt_panes() {
        let bar = with_pair(status(host, &session), pair);
        if matches!(bar, ServerMsg::Status { .. }) {
            let _ = write_frame(&writer, BAR_ID, &bar);
        }
    }
}

fn with_pair(mut reply: ServerMsg, pair: Option<PairFacts>) -> ServerMsg {
    if let ServerMsg::Status { bar: Some(bar), .. } = &mut reply {
        bar.pair = pair;
    }
    reply
}

fn store(host: &Host, key: &SessionKey) -> ServerMsg {
    match host.sessions.get(key) {
        Some(open) => ServerMsg::Store {
            path: open.store.clone(),
        },
        None => ServerMsg::Error {
            message: format!("{key} is not open"),
        },
    }
}

pub(super) fn live_snapshot(host: &Host) -> Result<ServeLive, String> {
    let busy = host
        .supervisor
        .lock()
        .map(|supervisor| supervisor.busy_threads())
        .map_err(|_| POISONED.to_string())?;
    Ok(ServeLive {
        open: host.sessions.open_threads(),
        busy,
        attached: host.clients.attached_threads(),
    })
}

fn thread_live_reply(host: &Host) -> ServerMsg {
    match live_snapshot(host) {
        Ok(live) => ServerMsg::ThreadLive {
            open: live.open.into_iter().collect(),
            busy: live.busy.into_iter().collect(),
            attached: live.attached.into_iter().collect(),
        },
        Err(message) => ServerMsg::Error { message },
    }
}

fn stage(host: &Host, key: &SessionKey, form: StageForm) -> ServerMsg {
    let thread = match key {
        SessionKey::Main => None,
        SessionKey::Thread(name) => Some(name),
    };
    host.sessions
        .get(key)
        .map(|open| open.stage(thread, form))
        .unwrap_or_else(|| ServerMsg::Error {
            message: format!("{key} is not open"),
        })
}

fn send_it(
    host: &Host,
    key: &SessionKey,
    command: SendItCommand,
    width: usize,
    link: &mut Link,
) -> (ServerMsg, Vec<Effect>) {
    if takes_slot(&command) {
        return slot(host, key, |key| {
            run_send_it(host, key, command, width, link)
        });
    }
    let Some(open) = host.sessions.get(key) else {
        let message = format!("{key} is not open");
        return (ServerMsg::Error { message }, Vec::new());
    };
    let at = link.shown.at(key, width, link.peer);
    let reply = match open.send_it(command, &at) {
        Ok(reply) => link.shown.reply(key, reply),
        Err(message) => ServerMsg::Error { message },
    };
    (reply, Vec::new())
}

fn takes_slot(command: &SendItCommand) -> bool {
    matches!(
        command,
        SendItCommand::Propose(_) | SendItCommand::Edit | SendItCommand::Go
    )
}

fn run_send_it(
    host: &Host,
    key: &SessionKey,
    command: SendItCommand,
    width: usize,
    link: &mut Link,
) -> Result<ServerMsg, String> {
    let open = host
        .sessions
        .get(key)
        .ok_or_else(|| format!("{key} is not open"))?;
    if matches!(command, SendItCommand::Go) {
        return Ok(run_go(&open, key, width, link));
    }
    let Link { wire, shown, peer } = link;
    open.sink.bind(wire.id, Arc::clone(wire.writer));
    let at = shown.at(key, width, *peer);
    let reply = asking(&open, wire, |ask| open.reply(command, &at, ask))
        .ok_or_else(|| "the connection is not usable".to_string());
    let ended = reply.and_then(|reply| match reply.proposal {
        None => Ok(shown.reply(key, reply)),
        Some(proposal) => {
            open.sink.start(wire.id, &proposal.sent);
            let outcome = open.turn(
                &proposal.sent,
                (
                    wire.reader.trace().map(|(_, number)| number),
                    super::log::PromptKind::Other,
                ),
            );
            if asks_after(&outcome) {
                ask_proposed(&open, wire);
            }
            turn_reply(outcome, || {
                shown.screen(key, open.proposed(proposal, width))
            })
        }
    });
    open.sink.unbind();
    ended
}

fn run_go(open: &OpenSession, key: &SessionKey, width: usize, link: &mut Link) -> ServerMsg {
    let Link { wire, shown, peer } = link;
    let at = shown.at(key, width, *peer);
    let reply = open.go(&at);
    shown.update(key, reply.shown);
    let Some(started) = reply.started else {
        return ServerMsg::Screen(reply.screen.into());
    };
    open.sink.start(wire.id, "/send-it go");
    open.sink.bind(wire.id, Arc::clone(wire.writer));
    open.session.send_it.show(&reply.screen.text);
    let (ended, prefill) = run(open, started, wire, width);
    if let Some(line) = prefill {
        open.sink.record(ServerMsg::Prefill { line });
    }
    open.sink.unbind();
    ServerMsg::Screen(Screen::text(ended).into())
}

fn claim(
    supervisor: &Mutex<Supervisor>,
    main: &Path,
    key: &SessionKey,
) -> Result<SessionKey, String> {
    step(supervisor, main, Input::Send(key.clone())).and_then(|effects| permit(&effects))
}

pub(super) fn slot(
    host: &Host,
    key: &SessionKey,
    run: impl FnOnce(&SessionKey) -> Result<ServerMsg, String>,
) -> (ServerMsg, Vec<Effect>) {
    movable_slot(host, key, |key| Some(run(key)))
}

pub(super) fn movable_slot(
    host: &Host,
    key: &SessionKey,
    run: impl FnOnce(&SessionKey) -> Option<Result<ServerMsg, String>>,
) -> (ServerMsg, Vec<Effect>) {
    match claim(&host.supervisor, &config_root(&host.store_dir), key) {
        Ok(key) => occupy(host, key, run, failed_turn),
        Err(message) => (ServerMsg::Error { message }, Vec::new()),
    }
}

pub(super) fn occupy(
    host: &Host,
    key: SessionKey,
    run: impl FnOnce(&SessionKey) -> Option<Result<ServerMsg, String>>,
    panicked: impl FnOnce() -> Option<Result<ServerMsg, String>>,
) -> (ServerMsg, Vec<Effect>) {
    let sink = session_sink(host, &key);
    let outcome = catch_unwind(AssertUnwindSafe(|| run(&key))).unwrap_or_else(|_| panicked());
    release(host, key, sink.as_deref(), outcome)
}

pub(super) fn failed_turn() -> Option<Result<ServerMsg, String>> {
    Some(Err(TURN_PANICKED.to_string()))
}

pub(super) fn release(
    host: &Host,
    key: SessionKey,
    sink: Option<&SocketSink>,
    outcome: Option<Result<ServerMsg, String>>,
) -> (ServerMsg, Vec<Effect>) {
    let Some(outcome) = outcome else {
        let message = HOLD_MOVED.to_string();
        return (ServerMsg::Error { message }, Vec::new());
    };
    let mut after = Vec::new();
    let free = || {
        after = step(
            &host.supervisor,
            &config_root(&host.store_dir),
            Input::TurnDone(key),
        )?;
        Ok(())
    };
    let reply = end_turn(sink, free, outcome);
    (reply, after)
}

fn session_sink(host: &Host, key: &SessionKey) -> Option<Arc<SocketSink>> {
    host.sessions.get(key).map(|open| Arc::clone(&open.sink))
}

fn watch_turn(
    host: &Host,
    key: &SessionKey,
    mode: WatchMode,
    wire: &mut Wire,
) -> std::io::Result<(ServerMsg, Vec<Effect>)> {
    let Some(open) = host.sessions.get(key) else {
        let message = format!("{key} is not open");
        return Ok((ServerMsg::Error { message }, Vec::new()));
    };
    let (sink, gate) = (Arc::clone(&open.sink), Arc::clone(&open.gate));
    let ask = chat_ask(key, &open.store);
    drop(open);
    let end = watch(&sink, mode, wire.id, wire.writer, || held_asks(&gate, &ask))?;
    Ok(match mode {
        WatchMode::Observe => (end, Vec::new()),
        WatchMode::Rebind { .. } => ask_rebound(host, key, end, wire),
    })
}

pub(super) fn run_turn(
    host: &Host,
    key: &SessionKey,
    text: &str,
    wire: &mut Wire,
    kind: super::log::PromptKind,
) -> Result<ServerMsg, String> {
    let open = host
        .sessions
        .get(key)
        .ok_or_else(|| format!("{key} is not open"))?;
    open.sink.start(wire.id, text);
    open.sink.bind(wire.id, Arc::clone(wire.writer));
    let reply = finish(
        &open,
        open.turn(text, (wire.reader.trace().map(|(_, number)| number), kind)),
        wire,
    );
    open.sink.unbind();
    reply
}

pub(super) fn turn_reply(
    outcome: Result<TurnOutcome, Box<dyn Error>>,
    ended: impl FnOnce() -> ServerMsg,
) -> Result<ServerMsg, String> {
    match outcome {
        Ok(TurnOutcome::Exit) => Err(STOPPED_MID_TURN.to_string()),
        Ok(TurnOutcome::Replied | TurnOutcome::Denied | TurnOutcome::Unanswered) => Ok(ended()),
        Err(e) => Err(e.to_string()),
    }
}

fn timeout_change(was: bool, now: bool) -> Option<Option<Duration>> {
    (!was && now).then_some(None)
}

fn read_frame(reader: &mut impl BufRead) -> std::io::Result<Option<String>> {
    let mut line = String::new();
    let read = reader
        .by_ref()
        .take(MAX_FRAME_BYTES as u64 + 1)
        .read_line(&mut line)?;
    Ok((read > 0).then_some(line))
}

fn on_session(
    host: &Host,
    thread: Option<&ThreadRef>,
    attached: &SessionKey,
    run: impl FnOnce(&SessionKey) -> ServerMsg,
) -> ServerMsg {
    match resolve_session(&host.store_dir, thread, attached) {
        Ok(key) => run(&key),
        Err(message) => ServerMsg::Error { message },
    }
}

fn try_session(
    host: &Host,
    thread: Option<&ThreadRef>,
    attached: &SessionKey,
    run: impl FnOnce(&SessionKey) -> std::io::Result<ServerMsg>,
) -> std::io::Result<ServerMsg> {
    match resolve_session(&host.store_dir, thread, attached) {
        Ok(key) => run(&key),
        Err(message) => Ok(ServerMsg::Error { message }),
    }
}

fn resolve_session(
    store: &Path,
    thread: Option<&ThreadRef>,
    attached: &SessionKey,
) -> Result<SessionKey, String> {
    match thread {
        None => Ok(attached.clone()),
        Some(typed) => find(&config_root(store), typed, Accepts::OPEN)
            .map(SessionKey::Thread)
            .map_err(|e| e.to_string()),
    }
}

fn resolve_target(
    store: &Path,
    target: &SendTarget,
    attached: &SessionKey,
) -> Result<SessionKey, String> {
    match target {
        SendTarget::Main => Ok(SessionKey::Main),
        SendTarget::Attached => resolve_session(store, None, attached),
        SendTarget::Thread(typed) => resolve_session(store, Some(typed), attached),
    }
}

fn after_close(attached: SessionKey, closed: &ThreadId, reply: &ServerMsg) -> SessionKey {
    match (&attached, reply) {
        (_, ServerMsg::Error { .. }) => attached,
        (SessionKey::Thread(id), _) if id == closed => SessionKey::Main,
        _ => attached,
    }
}

fn resolve_thread(store: &Path, typed: &ThreadRef) -> Result<ThreadId, String> {
    find(&config_root(store), typed, Accepts::OPEN).map_err(|e| e.to_string())
}

pub(super) fn resolve_attach(
    store: &Path,
    harness: ralph_core::chat_thread_model::ThreadHarness,
    req: SwitchRequest,
) -> Result<SessionKey, String> {
    match req {
        SwitchRequest::Create(opts) => {
            crate::chat::thread::open::create_for_switch(store, &opts, harness)
                .map(SessionKey::Thread)
        }
        SwitchRequest::Main => Ok(SessionKey::Main),
        SwitchRequest::Thread(typed) => find(&config_root(store), &typed, Accepts::OPEN)
            .map(SessionKey::Thread)
            .map_err(|e| e.to_string()),
    }
}

pub(super) fn permit_open(effects: &[Effect]) -> Result<(), String> {
    match effects.iter().find_map(|effect| match effect {
        Effect::Refuse(message) => Some(message.clone()),
        _ => None,
    }) {
        Some(message) => Err(message),
        None => Ok(()),
    }
}

fn permit_thread(effects: &[Effect]) -> Result<ThreadOp<ThreadId>, String> {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::RunThread(op) => Some(Ok(op.clone())),
            Effect::Refuse(message) => Some(Err(message.clone())),
            _ => None,
        })
        .unwrap_or_else(|| Err(POISONED.to_string()))
}

fn permit(effects: &[Effect]) -> Result<SessionKey, String> {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Run(key) => Some(Ok(key.clone())),
            Effect::Refuse(message) => Some(Err(message.clone())),
            _ => None,
        })
        .unwrap_or_else(|| Err(POISONED.to_string()))
}

fn answer_with(
    effects: &[Effect],
    meta: Option<SessionMeta>,
    serve_id: ServeId,
    head_seq: EventSeq,
) -> ServerMsg {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Answer { proto } => Some(hello_reply_with_identity(
                *proto,
                meta.clone(),
                serve_id,
                head_seq,
            )),
            Effect::Refuse(message) => Some(ServerMsg::Error {
                message: message.clone(),
            }),
            _ => None,
        })
        .unwrap_or_else(|| ServerMsg::Error {
            message: POISONED.to_string(),
        })
}

#[cfg(test)]
fn answer(effects: &[Effect]) -> ServerMsg {
    answer_with(effects, None, ServeId::default(), EventSeq::ZERO)
}

pub(super) mod action;
#[cfg(test)]
mod tests;

mod thread;
