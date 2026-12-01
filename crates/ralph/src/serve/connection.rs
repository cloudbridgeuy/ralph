use super::clients::{write_frame, Writer};
use super::{drive, step, Host, POISONED};
use crate::chat::thread::open::prepare_open;
use crate::chat::thread::thread_workers;
use crate::chat::thread_cmd::{merge_line, record_cli_merge, run as run_thread, ThreadEnv};
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_socket::MAX_FRAME_BYTES;
use ralph_core::chat_switch::SwitchRequest;
use ralph_core::chat_thread::{config_root, Accepts, ThreadId, ThreadRef};
use ralph_core::chat_thread_cmd::{OpenOpts, ThreadOp};
use ralph_core::serve_supervisor::{Effect, Input};
use ralph_core::worker::HANDOFF_TIMEOUT;
use ralph_server::chat::serve_proto::{
    decode_frame, hello_reply, ClientMsg, ServerMsg, ThreadRequest,
};
use ralph_server::chat::thread::find;
use ralph_server::warn::warn;
use ralph_server::workers::answer_permission as answer_worker_permission;
use std::cell::RefCell;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const READ_TIMEOUT: Duration = Duration::from_secs(30);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, PartialEq, Eq)]
struct Answer {
    thread: Option<ThreadRef>,
    worker: String,
    request: String,
    option: String,
}

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Hello(u32),
    Send {
        thread: Option<ThreadRef>,
        text: String,
    },
    Cancel(Option<ThreadRef>),
    Status(Option<ThreadRef>),
    Thread(ThreadOp),
    Answer(Answer),
    Attach(SwitchRequest),
    Shutdown,
    Refuse(String),
}

pub(super) fn handle(stream: UnixStream, host: &Host) -> std::io::Result<()> {
    stream.set_read_timeout(Some(READ_TIMEOUT))?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    let reader = BufReader::new(stream.try_clone()?);
    let writer: Writer = Arc::new(Mutex::new(stream));
    let mut client = None;
    let result = converse(reader, &writer, host, &mut client);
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
) -> std::io::Result<()> {
    let mut greeted = false;
    let mut attached = SessionKey::Main;
    while let Some(line) = read_frame(&mut reader)? {
        let frame = decode_frame::<ClientMsg>(line.trim_end());
        let id = frame.as_ref().map_or(0, |envelope| envelope.id);
        let action = classify(greeted, frame.map(|envelope| envelope.body));
        let closes = closes_on_error(&action);
        let mut after = Vec::new();
        let reply = match action {
            Action::Shutdown => {
                host.stop.store(true, Ordering::SeqCst);
                return Ok(());
            }
            Action::Refuse(message) => ServerMsg::Error { message },
            Action::Hello(proto) => match step(&host.supervisor, Input::Hello { proto }) {
                Ok(effects) => answer(&effects),
                Err(message) => ServerMsg::Error { message },
            },
            Action::Send { thread, text } => {
                match resolve_session(&host.store_dir, thread.as_ref(), &attached) {
                    Ok(key) => {
                        let (reply, effects) = send(host, &key, &text, id, writer);
                        after = effects;
                        reply
                    }
                    Err(message) => ServerMsg::Error { message },
                }
            }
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
            Action::Thread(op) => thread(host, op),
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
        if matches!(reply, ServerMsg::Hello { .. }) && client.is_none() {
            *client = Some(host.clients.greet(writer, id, &reply)?);
        } else {
            write_frame(writer, id, &reply)?;
        }
        if let Err(e) = drive(host, after) {
            warn(format!("ralph serve: close after a turn failed: {e}"));
        }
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
    let result = step(&host.supervisor, Input::Cancel(key.clone()))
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

fn answer_permission(host: &Host, key: &SessionKey, answer: &Answer) -> ServerMsg {
    let Some(store) = host.sessions.store(key) else {
        return ServerMsg::Error {
            message: format!("{key} is not open"),
        };
    };
    match answer_worker_permission(
        &store,
        HANDOFF_TIMEOUT,
        &answer.worker,
        &answer.request,
        &answer.option,
    ) {
        Ok(message) => ServerMsg::Done { message },
        Err(e) => ServerMsg::Error {
            message: e.to_string(),
        },
    }
}

fn thread(host: &Host, op: ThreadOp) -> ServerMsg {
    let result = match op {
        ThreadOp::Open(opts) => open(host, &opts),
        op => resolve_op(&host.store_dir, &op)
            .and_then(|resolved| step(&host.supervisor, Input::Thread(resolved)))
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
    let resolved_opts = OpenOpts {
        name: id,
        new: opts.new,
        auto: opts.auto,
        model: opts.model.clone(),
    };
    permit_open(&step(
        &host.supervisor,
        Input::Thread(ThreadOp::Open(resolved_opts)),
    )?)?;
    let effects = step(&host.supervisor, Input::Open(key.clone()))?;
    permit_open(&effects)?;
    match drive(host, effects).map_err(|e| e.to_string()) {
        Ok(()) => Ok(format!("{key} is open")),
        Err(message) => {
            step(&host.supervisor, Input::Closed(key))?;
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
    let message = run_thread(&ref_op, &env, &mut |_| Some(true), &|name| {
        thread_workers(&main, name)
    })?;
    if let ThreadOp::Merge { name, view } = op {
        record_cli_merge(&main, name, &merge_line(name, *view), &message);
    }
    let mut lines = notices.into_inner();
    lines.push(message);
    Ok(lines.join("\n"))
}

fn send(
    host: &Host,
    key: &SessionKey,
    text: &str,
    id: u64,
    writer: &Writer,
) -> (ServerMsg, Vec<Effect>) {
    let mut after = Vec::new();
    let run = step(&host.supervisor, Input::Send(key.clone())).and_then(|effects| permit(&effects));
    let result = run.and_then(|key| {
        let outcome = run_turn(host, &key, text, id, writer);
        after = step(&host.supervisor, Input::TurnDone(key))?;
        outcome
    });
    let reply = match result {
        Ok(()) => ServerMsg::TurnDone,
        Err(message) => ServerMsg::Error { message },
    };
    (reply, after)
}

fn run_turn(
    host: &Host,
    key: &SessionKey,
    text: &str,
    id: u64,
    writer: &Writer,
) -> Result<(), String> {
    let open = host
        .sessions
        .get(key)
        .ok_or_else(|| format!("{key} is not open"))?;
    open.sink.bind(id, Arc::clone(writer));
    let outcome = open.turn(text);
    open.sink.unbind();
    outcome.map(|_| ()).map_err(|e| e.to_string())
}

fn closes_on_error(action: &Action) -> bool {
    !matches!(
        action,
        Action::Send { .. }
            | Action::Cancel(_)
            | Action::Status(_)
            | Action::Thread(_)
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
        Ok(ClientMsg::Thread(cmd)) => match cmd.into_request() {
            ThreadRequest::Op(op) => Action::Thread(op),
            ThreadRequest::Attach(req) => Action::Attach(req),
        },
        Ok(ClientMsg::Answer {
            thread,
            worker,
            request,
            option,
        }) => Action::Answer(Answer {
            thread,
            worker,
            request,
            option,
        }),
        Ok(ClientMsg::Shutdown) => Action::Shutdown,
    }
}

fn permit_open(effects: &[Effect]) -> Result<(), String> {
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
            answer(&[Effect::Answer { proto: 2 }]),
            ServerMsg::Hello { proto: 2 }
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
                worker: "w1".into(),
                request: "per_1".into(),
                option: "once".into(),
            })
        };
        assert_eq!(answer(None), expected(None));
        assert_eq!(answer(Some("side")), expected(Some(tref("side"))));
        assert!(!closes_on_error(&expected(None)));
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
