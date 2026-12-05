use super::answer::{answer_permission, Answer};
use super::ask::{ask_proposed, asking, asks_after, Wire};
use super::blocked::standing_reply;
use super::clients::{client_writer, write_frame, Writer};
use super::close::{close_thread, settle_thread, Settlement};
use super::held::{held_reach, reply_then, reshow};
use super::open::OpenSession;
use super::send_it::{run, Shown};
use super::{drive, step, Host, POISONED};
use crate::chat::thread::open::prepare_open;
use crate::chat::thread::{label_in, thread_dir, thread_workers};
use crate::chat::thread_cmd::{merge_line, record_cli_merge, run as run_thread, ThreadEnv};
use ralph_core::chat_answer::AnswerTarget;
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_send_it::SendItCommand;
use ralph_core::chat_socket::MAX_FRAME_BYTES;
use ralph_core::chat_switch::SwitchRequest;
use ralph_core::chat_thread::{config_root, Accepts, AutoMode, ThreadId, ThreadRef};
use ralph_core::chat_thread_cmd::{OpenOpts, ThreadOp};
use ralph_core::serve_close::{CloseId, Consent};
use ralph_core::serve_supervisor::{Effect, Input, Supervisor};
use ralph_server::chat::send_it::Screen;
use ralph_server::chat::serve_proto::{
    decode_frame, hello_reply, ClientMsg, ServerMsg, StageForm, ThreadRequest,
};
use ralph_server::chat::session::PeerUid;
use ralph_server::chat::thread::find;
use ralph_server::warn::{warn, warn_if_err};
use std::cell::RefCell;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const READ_TIMEOUT: Duration = Duration::from_secs(30);
pub(super) const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    Hello(u32),
    Send {
        thread: Option<ThreadRef>,
        text: String,
    },
    Cancel(Option<ThreadRef>),
    Status(Option<ThreadRef>),
    Standing,
    Stage {
        thread: Option<ThreadRef>,
        form: StageForm,
    },
    SendIt {
        thread: Option<ThreadRef>,
        command: SendItCommand,
        width: usize,
    },
    Thread(ThreadOp),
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
    let mut attached = SessionKey::Main;
    while let Some(line) = read_frame(&mut reader)? {
        let frame = decode_frame::<ClientMsg>(line.trim_end());
        let id = frame.as_ref().map_or(0, |envelope| envelope.id);
        let action = classify(greeted, frame.map(|envelope| envelope.body));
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
                Ok(effects) => answer(&effects),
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
            Action::Status(thread) => {
                match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                    Ok(key) => status(host, &key),
                    Err(message) => ServerMsg::Error { message },
                }
            }
            Action::Standing => standing_reply(&host.sessions, &host.store_dir, writer),
            Action::Stage { thread, form } => {
                match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                    Ok(key) => stage(host, &key, form),
                    Err(message) => ServerMsg::Error { message },
                }
            }
            Action::Thread(op) => thread(host, op),
            Action::Close { name, auto } => match resolve_thread(&host.store_dir, &name) {
                Ok(name) => {
                    let (reply, effects) = close_thread(host, &name, auto);
                    after = effects;
                    attached = after_close(attached, &name, &reply);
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
            Action::Attach(req) => match resolve_attach(&host.store_dir, req) {
                Ok(key) => {
                    attached = key;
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
            let outcome = open.turn(&proposal.sent);
            if asks_after(&outcome) {
                ask_proposed(&open, wire);
            }
            outcome
                .map(|_| shown.screen(key, open.proposed(proposal, width)))
                .map_err(|e| e.to_string())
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

fn thread(host: &Host, op: ThreadOp) -> ServerMsg {
    let result = match op {
        ThreadOp::Open(opts) => open(host, &opts),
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
            .and_then(|op| run_thread_op(host, &op)),
    };
    match result {
        Ok(message) => ServerMsg::Done { message },
        Err(message) => ServerMsg::Error { message },
    }
}

fn open(host: &Host, opts: &OpenOpts) -> Result<String, String> {
    let (_, id) = prepare_open(&host.store_dir, opts)?;
    let key = SessionKey::Thread(id.clone());
    let label = label_in(&thread_dir(&config_root(&host.store_dir), &id), &id);
    let resolved_opts = OpenOpts {
        name: id,
        new: opts.new,
        auto: opts.auto,
        model: opts.model.clone(),
    };
    permit_open(&step(
        &host.supervisor,
        &config_root(&host.store_dir),
        Input::Thread(ThreadOp::Open(resolved_opts)),
    )?)?;
    let effects = step(
        &host.supervisor,
        &config_root(&host.store_dir),
        Input::Open(key.clone()),
    )?;
    permit_open(&effects)?;
    match drive(host, effects).map_err(|e| e.to_string()) {
        Ok(()) => Ok(format!("thread {label} is open")),
        Err(message) => {
            step(
                &host.supervisor,
                &config_root(&host.store_dir),
                Input::Closed(key),
            )?;
            Err(message)
        }
    }
}

fn run_thread_op(host: &Host, op: &ThreadOp<ThreadId>) -> Result<String, String> {
    let main = config_root(&host.store_dir);
    let notices = RefCell::new(Vec::new());
    let env = ThreadEnv {
        store_dir: &host.store_dir,
        in_thread: false,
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
    let message = run_thread(&ref_op, &env, &mut |_| Some(true), &|name| {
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

fn slot(
    host: &Host,
    key: &SessionKey,
    run: impl FnOnce(&SessionKey) -> Result<ServerMsg, String>,
) -> (ServerMsg, Vec<Effect>) {
    let mut after = Vec::new();
    let result = claim(&host.supervisor, &config_root(&host.store_dir), key).and_then(|key| {
        let outcome = run(&key);
        after = step(
            &host.supervisor,
            &config_root(&host.store_dir),
            Input::TurnDone(key),
        )?;
        outcome
    });
    let reply = result.unwrap_or_else(|message| ServerMsg::Error { message });
    (reply, after)
}

fn send(host: &Host, key: &SessionKey, text: &str, wire: &mut Wire) -> (ServerMsg, Vec<Effect>) {
    slot(host, key, |key| {
        run_turn(host, key, text, wire).map(|()| ServerMsg::TurnDone)
    })
}

fn run_turn(host: &Host, key: &SessionKey, text: &str, wire: &mut Wire) -> Result<(), String> {
    let open = host
        .sessions
        .get(key)
        .ok_or_else(|| format!("{key} is not open"))?;
    open.sink.bind(wire.id, Arc::clone(wire.writer));
    let outcome = open.turn(text);
    if asks_after(&outcome) {
        ask_proposed(&open, wire);
    }
    open.sink.unbind();
    outcome.map(|_| ()).map_err(|e| e.to_string())
}

fn closes_on_error(action: &Action) -> bool {
    !matches!(
        action,
        Action::Send { .. }
            | Action::Cancel(_)
            | Action::Status(_)
            | Action::Standing
            | Action::Stage { .. }
            | Action::SendIt { .. }
            | Action::Thread(_)
            | Action::Close { .. }
            | Action::Settle { .. }
            | Action::Answer(_)
            | Action::Attach(_)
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
        ThreadOp::Ls => Ok(ThreadOp::Ls),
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
        Ok(ClientMsg::Standing) => Action::Standing,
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
        Ok(ClientMsg::Thread(cmd)) => match cmd.into_request() {
            ThreadRequest::Op(op) => Action::Thread(op),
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

fn answer(effects: &[Effect]) -> ServerMsg {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Answer { proto } => Some(hello_reply(*proto)),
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
mod tests {
    use super::*;
    use ralph_server::chat::serve_proto::ThreadCmd;

    #[test]
    fn answer_maps_hello_and_refusals() {
        assert!(matches!(
            answer(&[Effect::Answer { proto: 5 }]),
            ServerMsg::Hello { proto: 5 }
        ));
        assert!(matches!(
            answer(&[Effect::Answer { proto: 1 }]),
            ServerMsg::Error { .. }
        ));
        let ServerMsg::Error { message } = answer(&[Effect::Refuse("down".into())]) else {
            panic!("expected error");
        };
        assert_eq!(message, "down");
    }

    #[test]
    fn the_read_timeout_changes_only_when_a_connection_is_greeted() {
        assert_eq!(timeout_change(false, true), Some(None));
        assert_eq!(timeout_change(true, true), None);
        assert_eq!(timeout_change(false, false), None);
    }

    fn side() -> ThreadId {
        ThreadId::parse("side").unwrap()
    }

    fn done() -> ServerMsg {
        ServerMsg::Done {
            message: String::new(),
        }
    }

    #[test]
    fn the_closing_connection_returns_to_main_and_resolves_there() {
        let attached = after_close(SessionKey::Thread(side()), &side(), &done());
        assert_eq!(attached, SessionKey::Main);
        let key = resolve_session(Path::new("/nonexistent"), None, &attached).unwrap();
        assert_eq!(key, SessionKey::Main);
    }

    #[test]
    fn a_refused_close_keeps_the_attached_thread() {
        let refused = ServerMsg::Error {
            message: "no".into(),
        };
        let attached = SessionKey::Thread(side());
        assert_eq!(after_close(attached.clone(), &side(), &refused), attached);
    }

    #[test]
    fn a_close_of_another_thread_keeps_the_attachment() {
        let attached = SessionKey::Thread(ThreadId::parse("other").unwrap());
        assert_eq!(after_close(attached.clone(), &side(), &done()), attached);
        assert_eq!(
            after_close(SessionKey::Main, &side(), &done()),
            SessionKey::Main
        );
    }

    fn tref(s: &str) -> ThreadRef {
        ThreadRef::parse(s).unwrap()
    }

    #[test]
    fn classify_routes_a_send_to_a_session_key() {
        let send = |thread: Option<&str>| {
            classify(
                true,
                Ok(ClientMsg::Send {
                    thread: thread.map(tref),
                    text: "hi".into(),
                }),
            )
        };
        assert_eq!(
            send(None),
            Action::Send {
                thread: None,
                text: "hi".into()
            }
        );
        assert_eq!(
            send(Some("side")),
            Action::Send {
                thread: Some(tref("side")),
                text: "hi".into()
            }
        );
        assert_eq!(
            classify(
                false,
                Ok(ClientMsg::Send {
                    thread: None,
                    text: "hi".into()
                })
            ),
            Action::Refuse("unexpected message before hello".into())
        );
    }

    #[test]
    fn classify_routes_cancel_and_status_to_a_session_key() {
        assert_eq!(
            classify(true, Ok(ClientMsg::Cancel { thread: None })),
            Action::Cancel(None)
        );
        assert_eq!(
            classify(true, Ok(ClientMsg::Status { thread: None })),
            Action::Status(None)
        );
        assert!(!closes_on_error(&Action::Cancel(None)));
        assert!(!closes_on_error(&Action::Status(None)));
    }

    #[test]
    fn classify_routes_an_answer_to_a_session_key() {
        let answer = |thread: Option<&str>| {
            classify(
                true,
                Ok(ClientMsg::Answer {
                    thread: thread.map(tref),
                    worker: "w1".into(),
                    request: "per_1".into(),
                    option: "once".into(),
                }),
            )
        };
        let expected = |thread| {
            Action::Answer(Answer {
                thread,
                target: AnswerTarget::parse("w1").unwrap(),
                request: "per_1".into(),
                option: "once".into(),
            })
        };
        assert_eq!(answer(None), expected(None));
        assert_eq!(answer(Some("side")), expected(Some(tref("side"))));
        assert!(!closes_on_error(&expected(None)));
    }

    #[test]
    fn classify_refuses_an_answer_whose_worker_is_not_a_dashed_id() {
        assert_eq!(
            classify_answer_worker("bad id"),
            Action::Refuse("Worker id 'bad id' may only use letters, digits and dashes.".into())
        );
    }

    #[test]
    fn classify_refuses_an_answer_with_an_empty_worker() {
        assert_eq!(
            classify_answer_worker(""),
            Action::Refuse("Worker id is empty.".into())
        );
    }

    #[test]
    fn classify_refuses_an_at_sign_worker_that_is_not_chat() {
        assert_eq!(
            classify_answer_worker("@w1"),
            Action::Refuse("Worker id '@w1' may only use letters, digits and dashes.".into())
        );
    }

    fn classify_answer_worker(worker: &str) -> Action {
        classify(
            true,
            Ok(ClientMsg::Answer {
                thread: None,
                worker: worker.into(),
                request: "per_1".into(),
                option: "once".into(),
            }),
        )
    }

    #[test]
    fn switch_changes_the_send_key() {
        let switch = classify(
            true,
            Ok(ClientMsg::Thread(ThreadCmd::Switch { name: tref("side") })),
        );
        assert_eq!(switch, Action::Attach(SwitchRequest::Thread(tref("side"))));
    }

    #[test]
    fn refusal_keeps_the_connection_open() {
        let send = Action::Send {
            thread: None,
            text: "hi".into(),
        };
        assert!(!closes_on_error(&send));
        assert!(!closes_on_error(&Action::Thread(ThreadOp::Ls)));
        assert!(closes_on_error(&Action::Hello(1)));
        assert!(closes_on_error(&Action::Refuse("bad".into())));
    }

    #[test]
    fn permit_maps_run_and_refusals() {
        assert_eq!(
            permit(&[Effect::Run(SessionKey::Main)]),
            Ok(SessionKey::Main)
        );
        assert_eq!(
            permit(&[Effect::Refuse("down".into())]),
            Err("down".to_string())
        );
    }

    #[test]
    fn propose_and_edit_are_refused_while_the_session_is_busy() {
        let (supervisor, _) = Supervisor::start();
        let supervisor = Mutex::new(supervisor);
        let propose = SendItCommand::Propose("ship it".into());
        assert!(takes_slot(&propose));
        assert!(takes_slot(&SendItCommand::Edit));
        assert!(!takes_slot(&SendItCommand::Status));
        assert_eq!(
            claim(&supervisor, Path::new("chat"), &SessionKey::Main),
            Ok(SessionKey::Main)
        );
        assert_eq!(
            claim(&supervisor, Path::new("chat"), &SessionKey::Main),
            Err("main is busy".to_string())
        );
    }

    #[test]
    fn a_go_is_accepted_while_another_session_runs_a_turn() {
        let (supervisor, _) = Supervisor::start();
        let supervisor = Mutex::new(supervisor);
        let side = SessionKey::Thread(ThreadId::parse("side").unwrap());
        step(&supervisor, Path::new("chat"), Input::Open(side.clone())).unwrap();
        assert!(takes_slot(&SendItCommand::Go));
        assert_eq!(
            claim(&supervisor, Path::new("chat"), &side),
            Ok(side.clone())
        );
        assert_eq!(
            claim(&supervisor, Path::new("chat"), &SessionKey::Main),
            Ok(SessionKey::Main)
        );
        assert_eq!(
            claim(&supervisor, Path::new("chat"), &SessionKey::Main),
            Err("main is busy".to_string())
        );
    }

    #[test]
    fn a_reply_with_no_open_question_gets_no_frame() {
        let reply = || {
            Ok(ClientMsg::Reply {
                answer: ralph_server::chat::serve_proto::AskReply::Line(None),
            })
        };
        assert_eq!(classify(true, reply()), Action::Ignore);
        assert_eq!(
            classify(false, reply()),
            Action::Refuse("unexpected message before hello".into())
        );
    }

    #[test]
    fn classify_gates_on_hello() {
        assert_eq!(
            classify(false, Ok(ClientMsg::Hello { proto: 1 })),
            Action::Hello(1)
        );
        assert_eq!(
            classify(false, Ok(ClientMsg::Shutdown)),
            Action::Refuse("unexpected message before hello".into())
        );
        assert_eq!(classify(true, Ok(ClientMsg::Shutdown)), Action::Shutdown);
        assert_eq!(
            classify(true, Err("bad".into())),
            Action::Refuse("bad".into())
        );
    }

    #[test]
    fn serve_switch_by_label_attaches_the_id() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let name = tref("auth fix");
        let id = crate::chat::thread::alloc::open_or_create(&main, &name, false).unwrap();
        let attached = resolve_attach(&main, SwitchRequest::Thread(name)).unwrap();
        assert_eq!(attached, SessionKey::Thread(id));
    }

    #[test]
    fn serve_open_duplicate_label_replies_ambiguous() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let name = tref("auth fix");
        crate::chat::thread::alloc::open_or_create(&main, &name, false).unwrap();
        crate::chat::thread::alloc::open_or_create(&main, &name, true).unwrap();
        let opts = OpenOpts {
            name,
            new: false,
            auto: None,
            model: None,
        };
        let err = prepare_open(&main, &opts).unwrap_err();
        assert_eq!(err, "2 threads are named 'auth fix': t1, t2. Use the id.");
    }
}
