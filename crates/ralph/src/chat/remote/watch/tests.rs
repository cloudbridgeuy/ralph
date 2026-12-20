use super::super::tests::{at, pair_session, sock_path};
use super::super::{arrive, deliver};
use super::*;
use ralph_core::chat_memory::Trigger;
use ralph_core::program_status::{Report, State};
use ralph_core::serve_event_log::{EventSeq, ReplayOutcome};
use ralph_core::serve_hold_seat::{HoldId, ResumeNumber};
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
    ServerMsg::Watching {
        sent: "go".into(),
        turn: None,
    }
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
    ServerMsg::ChatAsk {
        thread: None,
        label: None,
        content: BlockedContent {
            request_id: "r".into(),
            tool: "Bash".into(),
            summary: "ls".into(),
            options: Vec::new(),
            pending: Vec::new(),
        },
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
        gone: REPLY_LOST,
    };
    let watched = session.follow(mode(request), &mut person).unwrap();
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
    serve_turn(stream, Vec::new(), &mut |_| watches.remove(0))
}

fn serve_turn(
    stream: UnixStream,
    sent: Vec<ServerMsg>,
    asked: &mut dyn FnMut(&ClientMsg) -> Vec<ServerMsg>,
) -> Vec<(u64, ClientMsg)> {
    let mut got = Vec::new();
    let mut writer = &stream;
    for line in BufReader::new(&stream).lines() {
        let frame = decode_frame::<ClientMsg>(&line.unwrap()).unwrap();
        let reply = match &frame.body {
            ClientMsg::Hello { .. } => vec![ralph_server::chat::serve_proto::hello_reply(VERSION)],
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
            ClientMsg::Watch { .. } | ClientMsg::Hold { .. } | ClientMsg::HoldResume { .. } => {
                asked(&frame.body)
            }
            ClientMsg::Send { .. } => sent.clone(),
            ClientMsg::Replay { .. } => vec![ServerMsg::ReplayEnd {
                head_seq: EventSeq::ZERO,
                outcome: ReplayOutcome::Complete,
            }],
            _ => Vec::new(),
        };
        got.push((frame.id, frame.body));
        let drops = matches!(
            reply.last(),
            None | Some(ServerMsg::Turn { .. } | ServerMsg::Holding { .. })
        );
        for msg in reply {
            let id = match msg {
                ServerMsg::Notice { .. } => 0,
                _ => frame.id,
            };
            writer.write_all(encode_frame(id, &msg).as_bytes()).unwrap();
        }
        if drops {
            break;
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
    session.target = at(&dir.path().join("s.sock"));
    session.next_id.set(40);
    let listener = UnixListener::bind(sock_path(&session.target)).unwrap();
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

fn mode(request: Option<u64>) -> WatchMode {
    request.map_or(WatchMode::Observe, |request| WatchMode::Rebind {
        request,
        from: TurnCursor(0),
    })
}

fn watch(request: Option<u64>) -> ClientMsg {
    ClientMsg::Watch {
        thread: None,
        mode: mode(request),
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
    arrive(&session, false, false).unwrap();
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
    assert!(session.lost.take().is_none());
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
    let (mut session, peer) = pair_session(LIMIT);
    let wire = session.stream.lock().unwrap();
    wire.reader.get_ref().shutdown(Shutdown::Write).unwrap();
    drop((wire, peer));
    session.target = at(&dir.path().join("s.sock"));
    let listener = UnixListener::bind(sock_path(&session.target)).unwrap();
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
    assert_eq!(session.next_queued(), None);
    assert_eq!(session.prefill.take().as_deref(), Some("go"));
    drop(session);
    let sent = format!("{:?}", server.join().unwrap());
    assert!(!sent.contains("Send"), "{sent}");
}

#[test]
fn ctrl_c_after_a_reconnect_sends_one_cancel_and_waits_for_the_end() {
    let dir = tempfile::tempdir().unwrap();
    let (mut session, mut server) = pair_session(LIMIT);
    session.target = at(&dir.path().join("s.sock"));
    let listener = UnixListener::bind(sock_path(&session.target)).unwrap();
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
        gone: REPLY_LOST,
    };
    let watched = session.follow(mode(Some(7)), &mut person).unwrap();
    let _ = UnixStream::connect(sock_path(&session.target));
    let cancel = ClientMsg::Cancel { thread: None };
    let hello = ClientMsg::Hello { proto: VERSION };
    assert_eq!(side.join().unwrap(), [hello, cancel]);
    assert_eq!(watched, Watched::Played);
}

struct Rebound {
    session: RemoteSession,
    events: Vec<TurnEvent>,
    cursors: Vec<usize>,
}

fn rebound(
    sent: Vec<ServerMsg>,
    mut watched: impl FnMut(TurnCursor) -> Vec<ServerMsg> + Send + 'static,
) -> Rebound {
    let dir = tempfile::tempdir().unwrap();
    let (mut session, first) = pair_session(LIMIT);
    session.target = at(&dir.path().join("s.sock"));
    let listener = UnixListener::bind(sock_path(&session.target)).unwrap();
    let screen = Screen::default();
    session.sink = Box::new(screen.clone());
    let server = thread::spawn(move || {
        let mut cursors = Vec::new();
        let mut played = |asked: &ClientMsg| match asked {
            ClientMsg::Watch {
                mode: WatchMode::Rebind { from, .. },
                ..
            } => {
                cursors.push(from.0);
                watched(*from)
            }
            _ => vec![nothing()],
        };
        serve_turn(first, sent, &mut played);
        while !serve_turn(listener.accept().unwrap().0, Vec::new(), &mut played).is_empty() {}
        cursors
    });
    assert_eq!(deliver(&session, "go").unwrap(), None);
    session.end_session();
    drop(UnixStream::connect(sock_path(&session.target)));
    let cursors = server.join().unwrap();
    let mut events = screen.events.lock().unwrap().clone();
    events.retain(|event| *event != TurnEvent::Idle);
    Rebound {
        session,
        events,
        cursors,
    }
}

#[test]
fn each_rebind_starts_after_the_frames_it_has() {
    let prefill = ServerMsg::Prefill {
        line: "next".into(),
    };
    let mut plays = vec![
        vec![watching(), turn("c")],
        vec![watching(), turn("d"), prefill, ServerMsg::TurnDone],
    ]
    .into_iter();
    let seen = rebound(vec![turn("a"), turn("b")], move |_| plays.next().unwrap());
    assert_eq!(seen.cursors, [2, 3]);
    assert_eq!(seen.events, [said("a"), said("b"), said("c"), said("d")]);
    assert_eq!(seen.session.prefill.take().as_deref(), Some("next"));
}

#[test]
fn a_second_rebind_after_a_cut_loses_no_frame() {
    use ralph_core::turn_log::{TurnLog, TURN_LOG_BYTES};
    let mut log = TurnLog::new(7);
    let mut grow = move |frames: std::ops::Range<usize>, from: TurnCursor| {
        for frame in frames {
            log.push(TURN_LOG_BYTES / 4, turn(&frame.to_string()), true);
        }
        let page = log.page(from.0);
        let notice = ServerMsg::Notice { text: "cut".into() };
        let mut play = vec![watching()];
        play.extend(page.cut.then_some(notice));
        play.extend(page.frames);
        play
    };
    let mut plays = 0;
    let seen = rebound(vec![turn("0")], move |from| {
        plays += 1;
        if plays == 1 {
            return grow(0..8, from);
        }
        let mut play = grow(8..10, from);
        play.push(ServerMsg::TurnDone);
        play
    });
    assert_eq!(seen.cursors, [1, 5]);
    let kept = ["0", "4", "5", "6", "7", "6", "7", "8", "9"];
    assert_eq!(seen.events, kept.map(said));
}

#[test]
fn a_rebound_hold_suggestion_is_obeyed() {
    let hold = ServerMsg::Hold {
        line: "/hold w1".into(),
    };
    let play = vec![watching(), hold, ServerMsg::TurnDone];
    let seen = rebound(vec![turn("a")], move |_| play.clone());
    assert_eq!(seen.session.auto_hold.take().as_deref(), Some("/hold w1"));
}

#[test]
fn a_rebound_sender_that_got_no_answer_gets_its_line_back() {
    let play = vec![watching(), ServerMsg::Unanswered, ServerMsg::TurnDone];
    let seen = rebound(vec![turn("a")], move |_| play.clone());
    assert_eq!(seen.session.prefill.take().as_deref(), Some("go"));
}

#[test]
fn a_cancel_before_the_drop_is_sent_after_the_rebind() {
    let dir = tempfile::tempdir().unwrap();
    let (mut session, mut server) = pair_session(LIMIT);
    session.target = at(&dir.path().join("s.sock"));
    let listener = UnixListener::bind(sock_path(&session.target)).unwrap();
    server
        .write_all(encode_frame(1, &watching()).as_bytes())
        .unwrap();
    let side = thread::spawn(move || {
        let sent = serve(listener.accept().unwrap().0, Vec::new());
        let _ = server.write_all(encode_frame(1, &ServerMsg::TurnDone).as_bytes());
        sent.into_iter().map(|(_, msg)| msg).collect::<Vec<_>>()
    });
    let cancel = CancelToken::default();
    cancel.cancel();
    let lost = Lost {
        request: 7,
        from: TurnCursor(0),
        hold: None,
        resumes: ResumeNumber::default(),
        cancel,
        gives_back: false,
    };
    super::watch(&session, Some(lost)).unwrap();
    let socket = session.target.clone();
    drop(session);
    drop(UnixStream::connect(sock_path(&socket)));
    assert!(side
        .join()
        .unwrap()
        .contains(&ClientMsg::Cancel { thread: None }));
}

const HELD: HoldId = HoldId(std::num::NonZeroU64::MIN);

fn holding() -> ServerMsg {
    ServerMsg::Holding { hold_id: HELD }
}

fn resume(number: u64) -> ClientMsg {
    ClientMsg::HoldResume {
        thread: None,
        hold_id: HELD,
        number: ResumeNumber(number),
    }
}

fn rebind(request: u64, from: usize) -> ClientMsg {
    ClientMsg::Watch {
        thread: None,
        mode: WatchMode::Rebind {
            request,
            from: TurnCursor(from),
        },
    }
}

struct Held {
    request: u64,
    after: Vec<(u64, ClientMsg)>,
    events: Vec<TurnEvent>,
}

fn held(plays: Vec<Vec<ServerMsg>>) -> Held {
    let dir = tempfile::tempdir().unwrap();
    let (mut session, first) = pair_session(LIMIT);
    session.target = at(&dir.path().join("s.sock"));
    let listener = UnixListener::bind(sock_path(&session.target)).unwrap();
    let screen = Screen::default();
    session.sink = Box::new(screen.clone());
    let server = thread::spawn(move || {
        let mut plays = plays.into_iter();
        let mut play = |_: &ClientMsg| plays.next().unwrap_or_else(|| vec![nothing()]);
        let mut sent = serve_turn(first, Vec::new(), &mut play);
        loop {
            match serve_turn(listener.accept().unwrap().0, Vec::new(), &mut play) {
                more if more.is_empty() => return sent,
                more => sent.extend(more),
            }
        }
    });
    assert_eq!(deliver(&session, "/hold w1").unwrap(), None);
    session.end_session();
    drop(UnixStream::connect(sock_path(&session.target)));
    let mut sent = server.join().unwrap().into_iter();
    let (request, hold) = sent.next().unwrap();
    assert!(matches!(hold, ClientMsg::Hold { .. }));
    let mut events = screen.events.lock().unwrap().clone();
    events.retain(|event| *event != TurnEvent::Idle);
    Held {
        request,
        after: sent
            .filter(|(_, msg)| {
                matches!(msg, ClientMsg::Watch { .. } | ClientMsg::HoldResume { .. })
            })
            .collect(),
        events,
    }
}

#[test]
fn each_drop_of_a_hold_resumes_it_under_its_first_request_id() {
    let report = vec![holding(), turn("a"), ServerMsg::TurnDone];
    let seen = held(vec![vec![holding()], vec![holding()], report]);
    assert_eq!(
        seen.after,
        [(seen.request, resume(1)), (seen.request, resume(2))]
    );
    assert_eq!(seen.events, [said("a")]);
}

#[test]
fn a_hold_that_became_a_turn_while_away_is_rebound() {
    let seen = held(vec![
        vec![holding()],
        vec![error("gone")],
        vec![watching(), turn("a"), ServerMsg::TurnDone],
    ]);
    let sent = seen.after.into_iter().map(|(_, msg)| msg);
    assert_eq!(
        sent.collect::<Vec<_>>(),
        [resume(1), rebind(seen.request, 0)]
    );
    assert_eq!(seen.events, [said("a")]);
}

#[test]
fn a_drop_during_the_report_turn_of_a_resumed_hold_repeats_no_output() {
    let seen = held(vec![
        vec![holding()],
        vec![holding(), turn("a")],
        vec![error("gone")],
        vec![watching(), turn("b"), ServerMsg::TurnDone],
    ]);
    let last = seen.after.last().map(|(_, msg)| msg.clone());
    assert_eq!(last, Some(rebind(seen.request, 1)));
    assert_eq!(seen.events, [said("a"), said("b")]);
}

#[test]
fn a_resumed_hold_whose_turn_fails_keeps_the_chat_open() {
    let failed = vec![holding(), error("model failed")];
    let seen = held(vec![vec![holding()], failed]);
    assert_eq!(seen.after, [(seen.request, resume(1))]);
}
