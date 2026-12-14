use super::answer::{answer_permission, Answer};
use super::ask::{ask_proposed, asking, asks_after, Wire};
use super::blocked::standing_reply;
use super::clients::{client_writer, write_frame, Writer};
use super::close::{close_thread, settle_thread, Settlement};
use super::command::{command, Caller};
use super::diff::run_diff;
use super::files::run_view;
use super::held::{held_asks, held_reach, reply_then, reshow};
use super::hold::hold;
use super::inbox::read_inbox;
use super::open::{attach, chat_ask, open_thread, OpenSession};
use super::recording::{end_turn, watch};
use super::remote_ops;
use super::send_it::{run, Shown};
use super::sink::SocketSink;
use super::turn_end::finish;
use super::{drive, step, Host, POISONED};
use crate::chat::thread::{label_in, thread_dir, thread_workers, ServeLive};
use crate::chat::thread_cmd::{merge_line, record_cli_merge, run as run_thread, ThreadEnv};
use ralph_core::chat_answer::AnswerTarget;
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_send_it::SendItCommand;
use ralph_core::chat_socket::{StoreKey, MAX_FRAME_BYTES};
use ralph_core::chat_switch::SwitchRequest;
use ralph_core::chat_thread::{config_root, Accepts, AutoMode, ThreadId, ThreadRef};
use ralph_core::chat_thread_cmd::{OpenOpts, ThreadOp};
use ralph_core::chat_thread_table::ThreadLive;
use ralph_core::chat_view::ViewPath;
use ralph_core::diff_command::DiffTarget;
use ralph_core::serve_close::{CloseId, Consent};
use ralph_core::serve_remote::{version_mismatch_server, FrameError, RemotePath};
use ralph_core::serve_supervisor::{Effect, Input, Supervisor};
use ralph_server::chat::send_it::Screen;
use ralph_server::chat::serve_proto::{
    decode_frame, hello_reply_with_meta, ClientMsg, HistoryOp, MuteOp, ServerMsg, SessionMeta,
    StageForm, ThreadRequest,
};
use ralph_server::chat::session::PeerUid;
use ralph_server::chat::thread::find;
use ralph_server::chat::turn::TurnOutcome;
use ralph_server::chat::workers_remote::RemoteStatus;
use ralph_server::warn::{warn, warn_if_err};
use std::cell::RefCell;
use std::error::Error;
use std::io::{BufRead, BufReader, Read};
use std::num::NonZeroUsize;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const STOPPED_MID_TURN: &str = "ralph serve stopped during this turn. Not sent again.";
const READ_TIMEOUT: Duration = Duration::from_secs(30);
pub(super) const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, PartialEq, Eq)]
pub(super) enum InboxMode {
    Read,
    Hold,
    Progress,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    Hello(u32),
    Send {
        thread: Option<ThreadRef>,
        text: String,
    },
    Inbox {
        thread: Option<ThreadRef>,
        line: String,
        mode: InboxMode,
    },
    Cancel(Option<ThreadRef>),
    Status(Option<ThreadRef>),
    Bar(Option<ThreadRef>),
    Store(Option<ThreadRef>),
    Standing,
    ThreadLive,
    Stage {
        thread: Option<ThreadRef>,
        form: StageForm,
    },
    SendIt {
        thread: Option<ThreadRef>,
        command: SendItCommand,
        width: usize,
    },
    Command {
        thread: Option<ThreadRef>,
        line: String,
        width: u16,
        links: ralph_core::program_status::MarkdownLinks,
    },
    Thread(ThreadOp, Consent),
    Close {
        name: ThreadRef,
        auto: Option<AutoMode>,
    },
    Settle {
        name: ThreadRef,
        id: CloseId,
        consent: Consent,
    },
    Answer(Answer),
    Attach(SwitchRequest),
    Watch {
        thread: Option<ThreadRef>,
        request: Option<u64>,
    },
    Mute(MuteOp),
    Recap(Option<ThreadRef>),
    Reprint {
        thread: Option<ThreadRef>,
        nth: NonZeroUsize,
    },
    History {
        thread: Option<ThreadRef>,
        op: HistoryOp,
    },
    Threads,
    Diff {
        thread: Option<ThreadRef>,
        target: DiffTarget,
    },
    View {
        thread: Option<ThreadRef>,
        path: ViewPath,
    },
    Shutdown,
    Ignore,
    Refuse(String),
}

struct Link<'a> {
    wire: Wire<'a>,
    shown: &'a mut Shown,
    peer: PeerUid,
}

pub(super) fn handle(stream: UnixStream, peer: PeerUid, host: &Host) -> std::io::Result<()> {
    stream.set_read_timeout(Some(READ_TIMEOUT))?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    let reader = BufReader::new(stream.try_clone()?);
    let writer = client_writer(stream);
    let mut client = None;
    let result = converse(reader, &writer, host, &mut client, peer);
    if let Some(client) = client {
        host.clients.detach(client);
    }
    result
}

fn converse(
    mut reader: BufReader<UnixStream>,
    writer: &Writer,
    host: &Host,
    client: &mut Option<u64>,
    peer: PeerUid,
) -> std::io::Result<()> {
    let mut greeted = false;
    let mut shown = Shown::default();
    let remote = RemoteStatus::default();
    let mut attached = SessionKey::Main;
    while let Some(line) = read_frame(&mut reader)? {
        let frame = decode_frame::<ClientMsg>(line.trim_end());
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
        let mut after = Vec::new();
        let reach = held_reach(&action, |thread| {
            resolve_session(&host.store_dir, thread, &attached).ok()
        });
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
                Ok(effects) => answer_with(&effects, session_meta(host)),
                Err(message) => ServerMsg::Error { message },
            },
            Action::Send { thread, text } => {
                match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                    Ok(key) => {
                        let mut wire = Wire {
                            id,
                            reader: &mut reader,
                            writer,
                        };
                        let (reply, effects) = send(host, &key, &text, &mut wire);
                        after = effects;
                        reply
                    }
                    Err(message) => ServerMsg::Error { message },
                }
            }
            Action::Inbox { thread, line, mode } => {
                match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                    Ok(key) => {
                        let mut wire = Wire {
                            id,
                            reader: &mut reader,
                            writer,
                        };
                        let (reply, effects) = slot(host, &key, |key| match mode {
                            InboxMode::Read => read_inbox(host, key, &line, &mut wire),
                            InboxMode::Hold => hold(host, key, &line, false, &mut wire),
                            InboxMode::Progress => hold(host, key, &line, true, &mut wire),
                        });
                        after = effects;
                        reply
                    }
                    Err(message) => ServerMsg::Error { message },
                }
            }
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
            Action::Cancel(thread) => {
                match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                    Ok(key) => cancel(host, &key),
                    Err(message) => ServerMsg::Error { message },
                }
            }
            Action::Status(thread) | Action::Bar(thread) => {
                match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                    Ok(key) => status(host, &key),
                    Err(message) => ServerMsg::Error { message },
                }
            }
            Action::Store(thread) => {
                match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                    Ok(key) => store(host, &key),
                    Err(message) => ServerMsg::Error { message },
                }
            }
            Action::Standing => standing_reply(host, writer),
            Action::ThreadLive => thread_live_reply(host),
            Action::Stage { thread, form } => {
                match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                    Ok(key) => stage(host, &key, form),
                    Err(message) => ServerMsg::Error { message },
                }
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
            Action::Answer(answer) => {
                match resolve_session(&host.store_dir, answer.thread.as_ref(), &attached) {
                    Ok(key) => answer_permission(host, &key, &answer),
                    Err(message) => ServerMsg::Error { message },
                }
            }
            Action::Watch { thread, request } => {
                match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                    Ok(key) => watch_turn(host, &key, request, id, writer)?,
                    Err(message) => ServerMsg::Error { message },
                }
            }
            Action::Mute(op) => remote_ops::mute(&host.store_dir, op),
            Action::Recap(thread) => {
                match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                    Ok(key) => remote_ops::recap(host, &key),
                    Err(message) => ServerMsg::Error { message },
                }
            }
            Action::Reprint { thread, nth } => {
                match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                    Ok(key) => remote_ops::reprint(host, &key, nth),
                    Err(message) => ServerMsg::Error { message },
                }
            }
            Action::History { thread, op } => {
                match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                    Ok(key) => remote_ops::history(host, &key, op),
                    Err(message) => ServerMsg::Error { message },
                }
            }
            Action::Threads => remote_ops::threads(host),
            Action::Diff { thread, target } => {
                match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                    Ok(key) => run_diff(host, &key, target, id, writer)?,
                    Err(message) => ServerMsg::Error { message },
                }
            }
            Action::View { thread, path } => {
                match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                    Ok(key) => run_view(host, &key, &path, id, writer)?,
                    Err(message) => ServerMsg::Error { message },
                }
            }
            Action::Attach(req) => match resolve_attach(&host.store_dir, req.clone())
                .and_then(|key| attach(host, &key, &req).map(|()| key))
            {
                Ok(key) => {
                    attached = key;
                    if let Some(cid) = *client {
                        host.clients.set_session(cid, attached.clone());
                    }
                    ServerMsg::Done {
                        message: format!("attached to {attached}"),
                    }
                }
                Err(message) => ServerMsg::Error { message },
            },
        };
        let written = if matches!(reply, ServerMsg::Hello { .. }) && client.is_none() {
            let joined = host.clients.greet(writer, id, &reply);
            joined.map(|joined| *client = Some(joined))
        } else {
            reshow(&host.sessions, writer, reach, &reply)
                .and_then(|()| write_frame(writer, id, &reply))
        };
        reply_then(written, || {
            if let Err(e) = drive(host, after) {
                warn(format!("ralph serve: close after a turn failed: {e}"));
            }
        })?;
        if closes && matches!(reply, ServerMsg::Error { .. }) {
            return Ok(());
        }
        let was = std::mem::replace(&mut greeted, true);
        if let Some(timeout) = timeout_change(was, greeted) {
            reader.get_ref().set_read_timeout(timeout)?;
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
            let outcome = open.turn(&proposal.sent);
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
        warn_if_err(
            write_frame(wire.writer, wire.id, &ServerMsg::Prefill { line }),
            "Failed to send the prefill frame",
        );
    }
    open.sink.unbind();
    ServerMsg::Screen(Screen::text(ended).into())
}

fn thread(host: &Host, op: ThreadOp, consent: Consent) -> ServerMsg {
    if needs_consent(&op) && consent == Consent::No {
        return ServerMsg::Error {
            message: "not confirmed: answer y at the question first".to_string(),
        };
    }
    let result = match op {
        ThreadOp::Open(opts) => open_thread(host, &opts),
        op => resolve_op(&host.store_dir, &op)
            .and_then(|resolved| {
                step(
                    &host.supervisor,
                    &config_root(&host.store_dir),
                    Input::Thread(resolved),
                )
            })
            .and_then(|effects| {
                let op = permit_thread(&effects)?;
                drive(host, effects).map_err(|e| e.to_string())?;
                Ok(op)
            })
            .and_then(|op| run_thread_op(host, &op, consent)),
    };
    match result {
        Ok(message) => ServerMsg::Done { message },
        Err(message) => ServerMsg::Error { message },
    }
}

fn needs_consent(op: &ThreadOp) -> bool {
    match op {
        ThreadOp::Drop(_) | ThreadOp::Merge { view: false, .. } => true,
        ThreadOp::Merge { view: true, .. }
        | ThreadOp::Ls { .. }
        | ThreadOp::Open(_)
        | ThreadOp::Pull(_)
        | ThreadOp::Park(_)
        | ThreadOp::Revive(_) => false,
    }
}

fn run_thread_op(host: &Host, op: &ThreadOp<ThreadId>, consent: Consent) -> Result<String, String> {
    let main = config_root(&host.store_dir);
    let notices = RefCell::new(Vec::new());
    let env = ThreadEnv {
        store_dir: &host.store_dir,
        current: None,
        live: &|_| ThreadLive::Idle,
        mid_turn: false,
        width: 80,
        display: None,
        notice: &|text| notices.borrow_mut().push(text.to_string()),
        curate: &|prompt, curator| crate::run_curator(prompt, curator),
    };
    let ref_op = op.map_name(ThreadRef::of);
    let merge = match op {
        ThreadOp::Merge { name, view } => {
            Some((name, *view, label_in(&thread_dir(&main, name), name)))
        }
        _ => None,
    };
    let mut confirmed = |_: &str| Some(consent == Consent::Yes);
    let message = run_thread(&ref_op, &env, &mut confirmed, &|name| {
        thread_workers(&main, name)
    })?;
    if let Some((name, view, label)) = merge {
        record_cli_merge(&main, name, &label, &merge_line(name, view), &message);
    }
    let mut lines = notices.into_inner();
    lines.push(message);
    Ok(lines.join("\n"))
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
    let key = match claim(&host.supervisor, &config_root(&host.store_dir), key) {
        Ok(key) => key,
        Err(message) => return (ServerMsg::Error { message }, Vec::new()),
    };
    let sink = session_sink(host, &key);
    let outcome = run(&key);
    let mut after = Vec::new();
    let free = || {
        after = step(
            &host.supervisor,
            &config_root(&host.store_dir),
            Input::TurnDone(key),
        )?;
        Ok(())
    };
    let reply = end_turn(sink.as_deref(), free, outcome);
    (reply, after)
}

fn session_sink(host: &Host, key: &SessionKey) -> Option<Arc<SocketSink>> {
    host.sessions.get(key).map(|open| Arc::clone(&open.sink))
}

fn watch_turn(
    host: &Host,
    key: &SessionKey,
    request: Option<u64>,
    id: u64,
    writer: &Writer,
) -> std::io::Result<ServerMsg> {
    let Some(open) = host.sessions.get(key) else {
        let message = format!("{key} is not open");
        return Ok(ServerMsg::Error { message });
    };
    let (sink, gate) = (Arc::clone(&open.sink), Arc::clone(&open.gate));
    let ask = chat_ask(key, &open.store);
    drop(open);
    watch(&sink, request, id, writer, || held_asks(&gate, &ask))
}

fn send(host: &Host, key: &SessionKey, text: &str, wire: &mut Wire) -> (ServerMsg, Vec<Effect>) {
    slot(host, key, |key| run_turn(host, key, text, wire))
}

pub(super) fn run_turn(
    host: &Host,
    key: &SessionKey,
    text: &str,
    wire: &mut Wire,
) -> Result<ServerMsg, String> {
    let open = host
        .sessions
        .get(key)
        .ok_or_else(|| format!("{key} is not open"))?;
    open.sink.start(wire.id, text);
    open.sink.bind(wire.id, Arc::clone(wire.writer));
    let reply = finish(&open, open.turn(text), wire);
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

fn closes_on_error(action: &Action) -> bool {
    !matches!(
        action,
        Action::Send { .. }
            | Action::Inbox { .. }
            | Action::Cancel(_)
            | Action::Status(_)
            | Action::Bar(_)
            | Action::Store(_)
            | Action::Standing
            | Action::ThreadLive
            | Action::Stage { .. }
            | Action::SendIt { .. }
            | Action::Command { .. }
            | Action::Thread(..)
            | Action::Close { .. }
            | Action::Settle { .. }
            | Action::Answer(_)
            | Action::Attach(_)
            | Action::Watch { .. }
            | Action::Mute(_)
            | Action::Recap(_)
            | Action::Reprint { .. }
            | Action::History { .. }
            | Action::Threads
            | Action::Diff { .. }
            | Action::View { .. }
    )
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

fn resolve_attach(store: &Path, req: SwitchRequest) -> Result<SessionKey, String> {
    match req {
        SwitchRequest::Main => Ok(SessionKey::Main),
        SwitchRequest::Thread(typed) => find(&config_root(store), &typed, Accepts::OPEN)
            .map(SessionKey::Thread)
            .map_err(|e| e.to_string()),
    }
}

fn resolve_op(store: &Path, op: &ThreadOp) -> Result<ThreadOp<ThreadId>, String> {
    let main = config_root(store);
    let lookup = |typed: &ThreadRef, accepts: Accepts| {
        find(&main, typed, accepts).map_err(|e| e.to_string())
    };
    match op {
        ThreadOp::Ls { merged } => Ok(ThreadOp::Ls { merged: *merged }),
        ThreadOp::Pull(name) => lookup(name, Accepts::OPEN).map(ThreadOp::Pull),
        ThreadOp::Park(name) => lookup(name, Accepts::OPEN).map(ThreadOp::Park),
        ThreadOp::Revive(name) => lookup(name, Accepts::PARKED).map(ThreadOp::Revive),
        ThreadOp::Drop(name) => lookup(name, Accepts::OPEN_OR_PARKED).map(ThreadOp::Drop),
        ThreadOp::Merge { name, view } => {
            lookup(name, Accepts::OPEN).map(|name| ThreadOp::Merge { name, view: *view })
        }
        ThreadOp::Open(opts) => lookup(&opts.name, Accepts::OPEN).map(|name| {
            ThreadOp::Open(OpenOpts {
                name,
                new: opts.new,
                auto: opts.auto,
                model: opts.model.clone(),
            })
        }),
    }
}

fn classify(greeted: bool, frame: Result<ClientMsg, String>) -> Action {
    match frame {
        Err(message) => Action::Refuse(message),
        Ok(ClientMsg::Hello { proto }) => Action::Hello(proto),
        Ok(_) if !greeted => Action::Refuse("unexpected message before hello".to_string()),
        Ok(ClientMsg::Send { thread, text }) => Action::Send { thread, text },
        Ok(ClientMsg::Cancel { thread }) => Action::Cancel(thread),
        Ok(ClientMsg::Status { thread }) => Action::Status(thread),
        Ok(ClientMsg::Bar { thread }) => Action::Bar(thread),
        Ok(ClientMsg::Store { thread }) => Action::Store(thread),
        Ok(ClientMsg::Standing) => Action::Standing,
        Ok(ClientMsg::ThreadLive) => Action::ThreadLive,
        Ok(ClientMsg::Stage { thread, form }) => Action::Stage { thread, form },
        Ok(ClientMsg::SendIt {
            thread,
            command,
            width,
        }) => Action::SendIt {
            thread,
            command,
            width,
        },
        Ok(ClientMsg::Command {
            thread,
            line,
            width,
            links,
        }) => Action::Command {
            thread,
            line,
            width,
            links,
        },
        Ok(ClientMsg::Thread(cmd)) => match cmd.into_request() {
            ThreadRequest::Op(op, consent) => Action::Thread(op, consent),
            ThreadRequest::Attach(req) => Action::Attach(req),
            ThreadRequest::Close(name, auto) => Action::Close { name, auto },
            ThreadRequest::Settle(name, id, consent) => Action::Settle { name, id, consent },
        },
        Ok(ClientMsg::Answer {
            thread,
            worker,
            request,
            option,
        }) => match AnswerTarget::parse(&worker) {
            Ok(target) => Action::Answer(Answer {
                thread,
                target,
                request,
                option,
            }),
            Err(e) => Action::Refuse(e.to_string()),
        },
        Ok(ClientMsg::Inbox { thread, line }) => Action::Inbox {
            thread,
            line,
            mode: InboxMode::Read,
        },
        Ok(ClientMsg::Hold {
            thread,
            line,
            progress,
        }) => Action::Inbox {
            thread,
            line,
            mode: if progress {
                InboxMode::Progress
            } else {
                InboxMode::Hold
            },
        },
        Ok(ClientMsg::Watch { thread, request }) => Action::Watch { thread, request },
        Ok(ClientMsg::Mute { op }) => Action::Mute(op),
        Ok(ClientMsg::Recap { thread }) => Action::Recap(thread),
        Ok(ClientMsg::Reprint { thread, nth }) => Action::Reprint { thread, nth },
        Ok(ClientMsg::History { thread, op }) => Action::History { thread, op },
        Ok(ClientMsg::Threads) => Action::Threads,
        Ok(ClientMsg::Diff { thread, target }) => Action::Diff { thread, target },
        Ok(ClientMsg::View { thread, path }) => Action::View { thread, path },
        Ok(ClientMsg::Shutdown) => Action::Shutdown,
        Ok(ClientMsg::Reply { .. }) => Action::Ignore,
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

fn session_meta(host: &Host) -> Option<SessionMeta> {
    let config_path = host
        .sessions
        .get(&SessionKey::Main)
        .map(|open| open.global_config.clone())
        .unwrap_or_else(ralph_server::config::config_path);
    Some(SessionMeta {
        store: RemotePath::from_path(&host.store_dir).ok()?,
        store_key: StoreKey::of(&host.store_dir),
        config_path: RemotePath::from_path(&config_path).ok()?,
    })
}

fn answer_with(effects: &[Effect], meta: Option<SessionMeta>) -> ServerMsg {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Answer { proto } => Some(hello_reply_with_meta(*proto, meta.clone())),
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
    answer_with(effects, None)
}

#[cfg(test)]
mod tests;
