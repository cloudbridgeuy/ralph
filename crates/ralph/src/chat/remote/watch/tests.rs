use super::super::tests::pair_session;
use super::super::{arrive, deliver};
use super::*;
use ralph_core::chat_answer::CHAT_TARGET;
use ralph_core::chat_memory::Trigger;
use ralph_core::program_status::{Report, State};
use ralph_core::turn_event::{TurnEvent, TurnSink};
use ralph_server::chat::port::{SessionPort, TurnCall};
use ralph_server::chat::serve_proto::{
    decode_frame, encode_frame, ClientMsg, ServerMsg, Standing, VERSION,
};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(5);

fn nothing() -> ServerMsg {
    ServerMsg::Done {
        message: String::new(),
    }
}

fn watching() -> ServerMsg {
    ServerMsg::Watching { sent: "go".into() }
}

fn turn(text: &str) -> ServerMsg {
    ServerMsg::Turn { event: said(text) }
}

fn said(text: &str) -> TurnEvent {
    TurnEvent::Warning(text.into())
}

fn error(message: &str) -> ServerMsg {
    ServerMsg::Error {
        message: message.into(),
    }
}

fn ask() -> ServerMsg {
    ServerMsg::Blocked {
        thread: None,
        label: None,
        worker: CHAT_TARGET.into(),
        content: Some(BlockedContent {
            request_id: "r".into(),
            tool: "Bash".into(),
            summary: "ls".into(),
            options: Vec::new(),
            pending: Vec::new(),
        }),
    }
}

#[derive(Clone, Default)]
struct Screen {
    events: Arc<Mutex<Vec<TurnEvent>>>,
    cancels: Option<CancelToken>,
}

impl TurnSink for Screen {
    fn emit(&self, event: TurnEvent) {
        self.events.lock().unwrap().push(event);
        if let Some(token) = &self.cancels {
            token.cancel();
        }
    }
}

struct Seen {
    watched: Watched,
    events: Vec<TurnEvent>,
    lines: Vec<String>,
    prompts: usize,
    sent: Vec<ClientMsg>,
}

fn follow(frames: &[ServerMsg], request: Option<u64>, cancels: Option<CancelToken>) -> Seen {
    let (mut session, mut server) = pair_session(LIMIT);
    for frame in frames {
        server.write_all(encode_frame(1, frame).as_bytes()).unwrap();
    }
    server.shutdown(Shutdown::Write).unwrap();
    let cancel = cancels.clone().unwrap_or_default();
    let screen = Screen {
        cancels,
        ..Screen::default()
    };
    session.sink = Box::new(screen.clone());
    let (mut lines, mut prompts) = (Vec::new(), 0);
    let mut person = Person {
        cancel: &cancel,
        say: &mut |line| lines.push(line.to_string()),
        prompt: &mut |_| prompts += 1,
    };
    let watched = session.follow(request, &mut person).unwrap();
    drop(session);
    let mut sent = String::new();
    server.read_to_string(&mut sent).unwrap();
    let sent = sent
        .lines()
        .map(|line| decode_frame::<ClientMsg>(line).unwrap().body)
        .collect();
    let events = screen.events.lock().unwrap().clone();
    Seen {
        watched,
        events,
        lines,
        prompts,
        sent,
    }
}

fn serve(stream: UnixStream, mut watches: Vec<Vec<ServerMsg>>) -> Vec<(u64, ClientMsg)> {
    let mut got = Vec::new();
    let mut writer = &stream;
    for line in BufReader::new(&stream).lines() {
        let frame = decode_frame::<ClientMsg>(&line.unwrap()).unwrap();
        let reply = match &frame.body {
            ClientMsg::Hello { .. } => vec![ServerMsg::Hello {
                proto: VERSION,
                meta: None,
            }],
            ClientMsg::Standing => vec![ServerMsg::Standing(Standing::default())],
            ClientMsg::Status { .. } => vec![ServerMsg::Status {
                report: Report {
                    state: State::Idle,
                    msg: None,
                },
                unread: 0,
                blocked: Vec::new(),
                turns: 0,
                stage: 0,
                bar: None,
            }],
            ClientMsg::Watch { .. } => watches.remove(0),
            _ => Vec::new(),
        };
        got.push((frame.id, frame.body));
        if reply.is_empty() {
            break;
        }
        for msg in reply {
            writer
                .write_all(encode_frame(frame.id, &msg).as_bytes())
                .unwrap();
        }
    }
    got
}

struct Dropped {
    request: u64,
    after: Vec<ClientMsg>,
    events: Vec<TurnEvent>,
}

fn dropped_after_a_send(watches: Vec<Vec<ServerMsg>>) -> Dropped {
    let dir = tempfile::tempdir().unwrap();
    let (mut session, first) = pair_session(LIMIT);
    session.socket = dir.path().join("s.sock");
    session.next_id.set(40);
    let listener = UnixListener::bind(&session.socket).unwrap();
    let screen = Screen::default();
    session.sink = Box::new(screen.clone());
    let server = thread::spawn(move || {
        let before = serve(first, Vec::new());
        let (second, _) = listener.accept().unwrap();
        (before, serve(second, watches))
    });
    assert_eq!(deliver(&session, "go").unwrap(), None);
    drop(session);
    let (before, after) = server.join().unwrap();
    let events = screen.events.lock().unwrap().clone();
    Dropped {
        request: before[0].0,
        after: after.into_iter().map(|(_, msg)| msg).collect(),
        events,
    }
}

fn watch(request: Option<u64>) -> ClientMsg {
    ClientMsg::Watch {
        thread: None,
        request,
    }
}

fn watches(sent: Vec<ClientMsg>) -> Vec<ClientMsg> {
    sent.into_iter()
        .filter(|msg| matches!(msg, ClientMsg::Watch { .. }))
        .collect()
}

#[test]
fn a_new_client_asks_to_watch_main() {
    let (session, server) = pair_session(LIMIT);
    let server = thread::spawn(|| serve(server, vec![vec![nothing()]]));
    arrive(&session, false).unwrap();
    drop(session);
    let last = server.join().unwrap().pop().map(|(_, msg)| msg);
    assert_eq!(last, Some(watch(None)));
}

#[test]
fn a_replayed_turn_reaches_the_terminal_in_order() {
    let frames = [watching(), turn("a"), turn("b"), ServerMsg::TurnDone];
    let seen = follow(&frames, None, None);
    assert_eq!(seen.events, [said("a"), said("b")]);
}

#[test]
fn a_dropped_client_watches_its_turn_after_reconnect() {
    let dropped = dropped_after_a_send(vec![vec![watching(), turn("late"), ServerMsg::TurnDone]]);
    assert_eq!(watches(dropped.after).len(), 1);
    assert_eq!(dropped.events.last(), Some(&said("late")));
}

#[test]
fn two_clients_start_at_different_request_ids() {
    assert_ne!(first_id(), first_id());
}

#[test]
fn a_lost_line_is_asked_for_by_its_request_id() {
    let dropped = dropped_after_a_send(vec![vec![watching(), ServerMsg::TurnDone]]);
    assert_eq!(watches(dropped.after), [watch(Some(dropped.request))]);
}

#[test]
fn a_send_that_never_arrived_is_reported_lost() {
    let dropped = dropped_after_a_send(vec![vec![nothing()], vec![nothing()]]);
    assert_eq!(
        watches(dropped.after),
        [watch(Some(dropped.request)), watch(None)]
    );
    let seen = follow(&[nothing()], Some(7), None);
    assert_eq!(seen.lines, ["reply lost, not sent again"]);
}

#[test]
fn an_answered_line_is_not_asked_for() {
    let (session, mut server) = pair_session(LIMIT);
    let done = encode_frame(1, &ServerMsg::TurnDone);
    server.write_all(done.as_bytes()).unwrap();
    let call = TurnCall {
        trigger: Trigger::User,
        logged: &[],
        sent: "go",
    };
    session.turn(&call, &CancelToken::default()).unwrap();
    assert_eq!(session.lost.get(), None);
}

#[test]
fn an_ask_is_prompted_once() {
    let seen = follow(&[watching(), ask(), ask(), ServerMsg::TurnDone], None, None);
    assert_eq!(seen.prompts, 1);
}

#[test]
fn a_drop_while_watching_says_the_turn_may_still_run() {
    let seen = follow(&[watching()], None, None);
    let last = "connection lost, stopped watching. The turn may still be running.";
    assert_eq!(seen.lines, ["watching main: go", last]);
}

#[test]
fn a_drop_while_watching_sends_nothing_again() {
    let seen = follow(&[watching()], Some(7), None);
    assert_eq!(
        (seen.watched, seen.sent),
        (Watched::Dropped, vec![watch(Some(7))])
    );
}

#[test]
fn with_nothing_to_watch_the_prompt_comes_at_once() {
    let seen = follow(&[nothing()], None, None);
    assert_eq!((seen.watched, seen.lines), (Watched::Nothing, Vec::new()));
}

#[test]
fn ctrl_c_while_watching_sends_no_cancel() {
    let token = CancelToken::default();
    let seen = follow(&[watching(), turn("a"), turn("b")], None, Some(token));
    assert_eq!(
        (seen.watched, seen.sent),
        (Watched::Stopped, vec![watch(None)])
    );
    assert_eq!(
        seen.lines.last().unwrap(),
        "stopped watching, the turn goes on"
    );
}

#[test]
fn an_error_that_ends_a_watched_turn_keeps_the_chat_open() {
    let seen = follow(&[watching(), error("model failed")], None, None);
    assert_eq!(
        (seen.watched, seen.lines),
        (
            Watched::Played,
            vec!["watching main: go".to_string(), "model failed".to_string()]
        )
    );
}

#[test]
fn a_queued_line_whose_write_failed_is_not_sent_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = pair_session(LIMIT).0;
    session.socket = dir.path().join("s.sock");
    let listener = UnixListener::bind(&session.socket).unwrap();
    let server = thread::spawn(move || {
        let sent = serve(listener.accept().unwrap().0, Vec::new());
        if let Some((_, ClientMsg::Send { .. })) = sent.last() {
            let refusal = encode_frame(1, &error("sent again"));
            let mut again = listener.accept().unwrap().0;
            again.write_all(refusal.as_bytes()).unwrap();
        }
        sent
    });
    session.typing.queued.set(true);
    assert_eq!(deliver(&session, "go").unwrap(), None);
    assert_eq!(session.next_queued(false), None);
    assert_eq!(session.prefill.take().as_deref(), Some("go"));
    drop(session);
    let sent = format!("{:?}", server.join().unwrap());
    assert!(!sent.contains("Send"), "{sent}");
}

#[test]
fn ctrl_c_after_a_reconnect_sends_one_cancel_and_waits_for_the_end() {
    let dir = tempfile::tempdir().unwrap();
    let (mut session, mut server) = pair_session(LIMIT);
    session.socket = dir.path().join("s.sock");
    let listener = UnixListener::bind(&session.socket).unwrap();
    let mut main = server.try_clone().unwrap();
    let side = thread::spawn(move || {
        let sent = serve(listener.accept().unwrap().0, Vec::new());
        main.write_all(encode_frame(1, &ServerMsg::TurnDone).as_bytes())
            .unwrap();
        sent.into_iter().map(|(_, msg)| msg).collect::<Vec<_>>()
    });
    for frame in [watching(), turn("a")] {
        server
            .write_all(encode_frame(1, &frame).as_bytes())
            .unwrap();
    }
    let cancel = CancelToken::default();
    session.sink = Box::new(Screen {
        cancels: Some(cancel.clone()),
        ..Screen::default()
    });
    let mut person = Person {
        cancel: &cancel,
        say: &mut |_| {},
        prompt: &mut |_| {},
    };
    let watched = session.follow(Some(7), &mut person).unwrap();
    let _ = UnixStream::connect(&session.socket);
    let cancel = ClientMsg::Cancel { thread: None };
    let hello = ClientMsg::Hello { proto: VERSION };
    assert_eq!(side.join().unwrap(), [hello, cancel]);
    assert_eq!(watched, Watched::Played);
}
