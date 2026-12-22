use super::*;
use crate::chat::thread::open::prepare_open;
use crate::serve::answer::Answer;
use crate::serve::hold::unless_moved;
use crate::serve::open::Turning;
use ralph_core::chat_answer::AnswerTarget;
use ralph_core::chat_thread_cmd::OpenOpts;
use ralph_core::serve_hold_seat::{
    Claim, HoldId, HoldSeat, ResumeNumber, Sitter, HOLD_REBIND_GRACE,
};
use ralph_server::chat::serve_proto::{hello_reply, ThreadCmd, VERSION};
use ralph_server::watches::locked;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

#[test]
fn answer_maps_hello_and_refusals() {
    assert!(matches!(
        answer(&[Effect::Answer { proto: VERSION }]),
        ServerMsg::Hello { proto, .. } if proto == VERSION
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
    let send = |target: SendTarget| {
        classify(
            true,
            Ok(ClientMsg::Send {
                target,
                text: "hi".into(),
            }),
        )
    };
    for target in [
        SendTarget::Attached,
        SendTarget::Main,
        SendTarget::Thread(tref("side")),
    ] {
        assert_eq!(
            send(target.clone()),
            Action::Send {
                target,
                text: "hi".into()
            }
        );
    }
    assert_eq!(
        classify(
            false,
            Ok(ClientMsg::Send {
                target: SendTarget::Attached,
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
    let bar = classify(true, Ok(ClientMsg::Bar { thread: None }));
    assert_eq!(bar, Action::Bar(None));
    assert!(!closes_on_error(&bar));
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
        target: SendTarget::Attached,
        text: "hi".into(),
    };
    assert!(!closes_on_error(&send));
    assert!(!closes_on_error(&Action::Thread(
        ThreadOp::Ls { merged: false },
        Consent::No
    )));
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
    let attached = resolve_attach(
        &main,
        ralph_core::chat_thread_model::ThreadHarness::Claude,
        SwitchRequest::Thread(name),
    )
    .unwrap();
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

fn screen() -> ServerMsg {
    ServerMsg::Prefill {
        line: "proposed".into(),
    }
}

#[test]
fn a_serve_stop_mid_turn_is_an_error_for_a_send_and_for_a_proposal() {
    for ended in [|| ServerMsg::TurnDone, screen] {
        assert_eq!(
            turn_reply(Ok(TurnOutcome::Exit), ended).err().as_deref(),
            Some("ralph serve stopped during this turn. Not sent again.")
        );
    }
}

#[test]
fn a_turn_that_did_not_exit_keeps_its_own_end() {
    for outcome in [
        TurnOutcome::Replied,
        TurnOutcome::Denied,
        TurnOutcome::Unanswered,
    ] {
        assert!(matches!(
            turn_reply(Ok(outcome), || ServerMsg::TurnDone),
            Ok(ServerMsg::TurnDone)
        ));
        assert!(matches!(
            turn_reply(Ok(outcome), screen),
            Ok(ServerMsg::Prefill { .. })
        ));
    }
    let failed = turn_reply(Err("boom".into()), || ServerMsg::TurnDone);
    assert_eq!(failed.err().as_deref(), Some("boom"));
}

#[test]
fn a_watch_that_ends_in_an_error_keeps_the_connection() {
    let body = serde_json::json!({"type": "watch", "thread": null, "mode": "observe"});
    let line = serde_json::json!({"v": VERSION, "id": 1, "body": body}).to_string();
    let frame = decode_frame::<ClientMsg>(&line)
        .map(|frame| frame.body)
        .map_err(|e| e.to_string());
    assert!(!closes_on_error(&classify(true, frame)));
}

#[test]
fn thread_live_classifies_non_closing_and_reports_busy_and_attached() {
    let action = classify(true, Ok(ClientMsg::ThreadLive));
    assert_eq!(action, Action::ThreadLive);
    assert!(!closes_on_error(&action));

    let root = tempfile::tempdir().unwrap();
    let (mut sup, _) = Supervisor::start();
    let t1 = side();
    sup.step(Input::Open(SessionKey::Thread(t1.clone())));
    sup.step(Input::Send(SessionKey::Thread(t1.clone())));
    let host = Host::over(root.path().to_path_buf(), sup);
    let buf: Writer = Arc::new(Mutex::new(Vec::<u8>::new()));
    let c1 = host.clients.greet(&buf, 1, &hello_reply(VERSION)).unwrap();
    let c2 = host.clients.greet(&buf, 1, &hello_reply(VERSION)).unwrap();
    host.clients.set_session(c1, SessionKey::Thread(t1.clone()));
    host.clients.set_session(c2, SessionKey::Thread(t1.clone()));
    assert!(matches!(
        thread_live_reply(&host),
        ServerMsg::ThreadLive { busy, attached, .. } if busy == [t1.clone()] && attached == [t1.clone()]
    ));
    host.clients.clear_session(&SessionKey::Thread(t1.clone()));
    assert!(matches!(
        thread_live_reply(&host),
        ServerMsg::ThreadLive { busy, attached, .. } if busy == [t1] && attached.is_empty()
    ));
}

#[test]
fn a_follow_request_is_routed_and_its_refusal_keeps_the_connection() {
    let action = classify(true, Ok(ClientMsg::Follow));
    assert_eq!(action, Action::Follow);
    assert!(!closes_on_error(&action));
    assert_eq!(
        classify(false, Ok(ClientMsg::Follow)),
        Action::Refuse("unexpected message before hello".into())
    );
}

#[test]
fn a_shown_screen_is_routed_and_keeps_the_connection() {
    use ralph_core::chat_pair::PairId;
    use ralph_server::chat::serve_proto::{Shows, WireScreen};
    let pair = PairId::parse("calm-otter").unwrap();
    let screen = WireScreen {
        text: "No live workers.".into(),
        styled: "No live workers.".into(),
        title: None,
    };
    let action = classify(
        true,
        Ok(ClientMsg::Show {
            pair: pair.clone(),
            screen: screen.clone(),
            shows: Shows::Question,
        }),
    );
    assert_eq!(action, Action::Show(pair, screen, Shows::Question));
    assert!(!closes_on_error(&action));
}

#[test]
fn a_pair_claim_is_routed_and_its_refusal_keeps_the_connection() {
    use ralph_core::chat_pair::{PairFacts, PairId, PairRole, PairSeat};
    let id = PairId::parse("calm-otter").unwrap();
    let seat = PairSeat {
        id: id.clone(),
        role: PairRole::Prompt,
    };
    let action = classify(true, Ok(ClientMsg::Pair(seat.clone())));
    assert_eq!(action, Action::Pair(seat.clone()));
    assert!(!closes_on_error(&action));
    assert_eq!(
        classify(false, Ok(ClientMsg::Pair(seat))),
        Action::Refuse("unexpected message before hello".into())
    );
    let facts = Some(PairFacts { id, outputs: 0 });
    let status = |bar| ServerMsg::Status {
        report: ralph_core::program_status::report_for(
            ralph_core::program_status::Phase::Prompt,
            &ralph_core::chat_status::Status::default(),
        ),
        unread: 0,
        blocked: Vec::new(),
        turns: 0,
        stage: 0,
        bar,
    };
    let stamped = with_pair(status(Some(Box::default())), facts.clone());
    assert!(matches!(stamped, ServerMsg::Status { bar: Some(bar), .. } if bar.pair == facts));
    let bare = with_pair(status(None), facts.clone());
    assert!(matches!(bare, ServerMsg::Status { bar: None, .. }));
    assert!(matches!(with_pair(done(), facts), ServerMsg::Done { .. }));
}

#[test]
fn a_send_for_another_thread_runs_on_that_thread_not_the_attached_one() {
    let root = tempfile::tempdir().unwrap();
    let main = root.path().join("chat");
    let name = tref("auth fix");
    let id = crate::chat::thread::alloc::open_or_create(&main, &name, false).unwrap();
    let (supervisor, _) = Supervisor::start();
    let supervisor = Mutex::new(supervisor);
    let other = SessionKey::Thread(id);
    step(&supervisor, &main, Input::Open(other.clone())).unwrap();
    for attached in [SessionKey::Main, SessionKey::Thread(side())] {
        let key = resolve_target(&main, &SendTarget::Thread(name.clone()), &attached).unwrap();
        assert_eq!(key, other);
        assert_eq!(claim(&supervisor, &main, &key), Ok(other.clone()));
        step(&supervisor, &main, Input::TurnDone(other.clone())).unwrap();
    }
}

#[test]
fn a_send_to_main_runs_on_main_while_attached_to_a_thread() {
    let root = tempfile::tempdir().unwrap();
    let main = root.path().join("chat");
    let attached = SessionKey::Thread(side());
    assert_eq!(
        resolve_target(&main, &SendTarget::Main, &attached),
        Ok(SessionKey::Main)
    );
    assert_eq!(
        resolve_target(&main, &SendTarget::Attached, &attached),
        Ok(attached)
    );
}

#[test]
fn switch_conflicting_auto_flags_match_open_error() {
    use ralph_core::chat_thread_cmd::{parse_thread_args, ThreadLine};
    let ThreadLine::Op(Err(open)) = parse_thread_args("open fresh --auto-merge --auto-drop") else {
        panic!("expected open refusal");
    };
    let ThreadLine::Switch(Err(switch)) =
        parse_thread_args("switch fresh --auto-merge --auto-drop")
    else {
        panic!("expected switch refusal");
    };
    assert_eq!(switch, open);
}

fn switch_line(store: &Path, line: &str) -> Result<SessionKey, String> {
    use ralph_core::chat_thread_cmd::{parse_thread_args, ThreadLine};
    use ralph_core::chat_thread_model::ThreadHarness;
    match parse_thread_args(line) {
        ThreadLine::Switch(Ok(request)) => resolve_attach(store, ThreadHarness::Claude, request),
        ThreadLine::Switch(Err(error)) => Err(error),
        _ => Err("not a switch".into()),
    }
}

fn switch_meta(store: &Path, id: &ThreadId) -> ralph_core::chat_thread::ThreadMeta {
    ralph_server::chat::fork::read_meta(&ralph_server::chat::thread::thread_dir(store, id)).unwrap()
}

#[test]
fn switch_model_persists_across_reopen_and_switch() {
    let root = tempfile::tempdir().unwrap();
    let main = root.path().join("chat");
    let SessionKey::Thread(id) = switch_line(&main, "switch fresh --model sonnet").unwrap() else {
        panic!("expected thread");
    };
    let before = switch_meta(&main, &id);
    assert_eq!(before.model.as_deref(), Some("sonnet"));
    let opts = OpenOpts {
        name: tref("fresh"),
        new: false,
        auto: None,
        model: None,
    };
    assert_eq!(prepare_open(&main, &opts).unwrap().1, id);
    assert_eq!(switch_meta(&main, &id), before);
    assert_eq!(
        switch_line(&main, "switch fresh").unwrap(),
        SessionKey::Thread(id)
    );
}

#[test]
fn switch_auto_modes_persist() {
    use ralph_core::chat_thread::AutoMode;
    for (flag, auto) in [
        ("--auto-merge", AutoMode::Merge),
        ("--auto-drop", AutoMode::Drop),
    ] {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let SessionKey::Thread(id) = switch_line(&main, &format!("switch fresh {flag}")).unwrap()
        else {
            panic!("expected thread");
        };
        assert_eq!(switch_meta(&main, &id).auto, Some(auto));
    }
}

#[test]
fn switch_existing_refuses_creation_flags_without_changing_metadata() {
    let root = tempfile::tempdir().unwrap();
    let main = root.path().join("chat");
    let id = crate::chat::thread::alloc::open_or_create(&main, &tref("fresh"), false).unwrap();
    let before = switch_meta(&main, &id);
    for flag in ["--model opus", "--auto-merge", "--auto-drop"] {
        let error = switch_line(&main, &format!("switch fresh {flag}")).unwrap_err();
        assert!(error.contains("fresh"), "{error}");
        assert!(error.contains("only when a thread is created"), "{error}");
        assert_eq!(switch_meta(&main, &id), before);
    }
}

#[test]
fn switch_existing_and_unknown_keep_their_behavior_after_flagged_creation() {
    let root = tempfile::tempdir().unwrap();
    let main = root.path().join("chat");
    let id = crate::chat::thread::alloc::open_or_create(&main, &tref("existing"), false).unwrap();
    assert_eq!(
        switch_line(&main, "switch existing").unwrap(),
        SessionKey::Thread(id)
    );
    assert!(switch_line(&main, "switch missing").is_err());
    assert!(switch_line(&main, "switch fresh --model sonnet").is_ok());
    assert!(switch_line(&main, "switch missing").is_err());
}

fn panicking_host() -> (tempfile::TempDir, Host) {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::over(dir.path().to_path_buf(), Supervisor::start().0);
    (dir, host)
}

fn next_send_runs(host: &Host) -> bool {
    locked(&host.supervisor)
        .step(Input::Send(SessionKey::Main))
        .contains(&Effect::Run(SessionKey::Main))
}

fn error_text(reply: ServerMsg) -> Option<String> {
    match reply {
        ServerMsg::Error { message } => Some(message),
        _ => None,
    }
}

fn caught<T>(run: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(run)).ok()
}

#[test]
fn a_panic_in_a_turn_frees_the_session() {
    let (_dir, host) = panicking_host();
    caught(|| slot(&host, &SessionKey::Main, |_| panic!("a turn panicked")));
    assert!(next_send_runs(&host));
}

#[test]
fn a_panic_in_a_turn_tells_the_client_the_turn_failed() {
    let (_dir, host) = panicking_host();
    let reply = caught(|| slot(&host, &SessionKey::Main, |_| panic!("a turn panicked")).0);
    assert_eq!(reply.and_then(error_text).as_deref(), Some(TURN_PANICKED));
}

#[test]
fn a_panic_in_a_turn_while_draining_closes_the_session() {
    let (_dir, host) = panicking_host();
    assert!(next_send_runs(&host));
    let cancel = locked(&host.supervisor).step(Input::Stop);
    assert_eq!(cancel, vec![Effect::Cancel(SessionKey::Main)]);
    let turn = || {
        occupy(
            &host,
            SessionKey::Main,
            |_| panic!("a turn panicked"),
            failed_turn,
        )
    };
    assert_eq!(
        caught(turn).map(|(_, after)| after),
        Some(vec![Effect::Close(SessionKey::Main)])
    );
}

fn held_seat() -> (Mutex<HoldSeat<()>>, HoldId, Sitter) {
    let seat = Mutex::new(HoldSeat::default());
    let id = HoldId(std::num::NonZeroU64::MIN);
    let sitter = locked(&seat).sit(id);
    (seat, id, sitter)
}

#[test]
fn a_panic_after_the_hold_moved_keeps_the_slot() {
    let (_dir, host) = panicking_host();
    assert!(next_send_runs(&host));
    let (seat, id, old) = held_seat();
    let moved_then_panicked = |_: &SessionKey| {
        locked(&seat).park(old, (), Instant::now() + HOLD_REBIND_GRACE);
        let claim = locked(&seat).claim(id, ResumeNumber(1));
        assert!(matches!(claim, Some(Claim::Taken(..))));
        panic!("the old hold thread panicked")
    };
    let hold = || {
        occupy(&host, SessionKey::Main, moved_then_panicked, || {
            unless_moved(&seat, old)
        })
    };
    let reply = caught(hold).map(|(reply, _)| reply);
    assert_eq!(reply.and_then(error_text).as_deref(), Some(HOLD_MOVED));
    assert!(!next_send_runs(&host));
}

#[test]
fn a_panic_in_a_hold_that_did_not_move_frees_the_slot() {
    let (_dir, host) = panicking_host();
    assert!(next_send_runs(&host));
    let (seat, _, sitter) = held_seat();
    let hold = || {
        occupy(
            &host,
            SessionKey::Main,
            |_| panic!("the hold thread panicked"),
            || unless_moved(&seat, sitter),
        )
    };
    let reply = caught(hold).map(|(reply, _)| reply);
    assert_eq!(reply.and_then(error_text).as_deref(), Some(TURN_PANICKED));
    assert!(next_send_runs(&host));
}

#[test]
fn a_panic_in_a_turn_leaves_the_session_idle() {
    let idle = AtomicBool::new(true);
    caught(|| {
        let _turning = Turning::start(&idle);
        panic!("a turn panicked")
    });
    assert!(idle.load(Ordering::SeqCst));
}

#[test]
fn a_message_sent_before_a_client_closes_is_still_handled_after_hello() {
    use ralph_server::chat::serve_proto::encode_frame;
    use std::io::Write;
    use std::os::unix::net::{UnixListener, UnixStream};

    let (dir, host) = panicking_host();
    let socket = dir.path().join("serve.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let mut peer = UnixStream::connect(&socket).unwrap();
    let (server, _) = listener.accept().unwrap();
    peer.write_all(encode_frame(1, &ClientMsg::Hello { proto: VERSION }).as_bytes())
        .unwrap();
    peer.write_all(encode_frame(2, &ClientMsg::Shutdown).as_bytes())
        .unwrap();
    drop(peer);

    let reader = TracedReader {
        reader: BufReader::new(ServeStream::from(server)),
        log: host.log,
        number: 0,
    };
    let writer: Writer = Arc::new(Mutex::new(Vec::<u8>::new()));
    let mut client = None;
    let outcome = converse(reader, &writer, &host, &mut client, PeerUid(0));
    assert!(outcome.is_ok(), "converse failed: {outcome:?}");
    assert!(
        host.stop.load(Ordering::SeqCst),
        "message sent before client closed was lost"
    );
}

#[test]
fn a_client_that_closes_before_handle_sets_timeouts_ends_cleanly() {
    use std::os::unix::net::{UnixListener, UnixStream};

    let (dir, host) = panicking_host();
    let socket = dir.path().join("serve.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let peer = UnixStream::connect(&socket).unwrap();
    let (server, _) = listener.accept().unwrap();
    drop(peer);

    let admitted = Admitted {
        stream: ServeStream::from(server),
        peer: PeerUid(0),
    };
    let outcome = handle(admitted, &host);
    assert!(outcome.is_ok(), "handle failed: {outcome:?}");
}
