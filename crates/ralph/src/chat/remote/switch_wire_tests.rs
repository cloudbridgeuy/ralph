use super::tests::pair_session;
use super::*;
use ralph_core::chat_status::{route_input, EmptySubmit, Route};
use ralph_core::chat_surf::Trail;
use ralph_core::chat_thread::{AutoMode, ThreadId, ThreadLabel};
use ralph_core::program_status::Report as StatusReport;
use ralph_core::serve_close::CloseId;
use ralph_server::chat::serve_proto::ThreadRequest;
use ralph_server::chat::serve_proto::{decode_frame, encode_frame};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::thread;

#[test]
fn switch_creation_flags_survive_client_routing_and_wire() {
    let request = |line: &str| {
        let route = route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new());
        thread_request(&route, Consent::No).unwrap().unwrap()
    };
    let plain = request("/thread switch fresh").into_request();
    for flag in ["--model sonnet", "--auto-merge", "--auto-drop"] {
        let line = format!("/thread switch fresh {flag}");
        let route = route_input(&line, 0, &EmptySubmit::default(), &BTreeSet::new());
        let Route::Switch {
            parsed: Ok(parsed), ..
        } = &route
        else {
            panic!("expected switch");
        };
        let command = thread_request(&route, Consent::No).unwrap().unwrap();
        assert_eq!(
            attached_after(None, &command),
            Some(ThreadRef::parse("fresh").unwrap())
        );
        let encoded = encode_frame(1, &command);
        let decoded = decode_frame::<ThreadCmd>(&encoded).unwrap().body;
        assert_eq!(
            decoded.into_request(),
            ThreadRequest::Attach(parsed.clone())
        );
        assert_ne!(command.into_request(), plain);
    }
}

fn thread_name(name: &str) -> ThreadRef {
    ThreadRef::parse(name).unwrap()
}

fn switch(name: &str) -> ThreadCmd {
    ThreadCmd::Switch {
        name: thread_name(name),
    }
}

fn close_id() -> CloseId {
    serde_json::from_str("1").unwrap()
}

fn status_reply() -> ServerMsg {
    ServerMsg::Status {
        report: StatusReport {
            state: State::Idle,
            msg: None,
        },
        unread: 0,
        blocked: Vec::new(),
        turns: 1,
        stage: 0,
        bar: None,
    }
}

fn run_surf(
    mut reply_thread: impl FnMut(&ThreadCmd, usize) -> ServerMsg + Send + 'static,
    drive: impl FnOnce(&RemoteSession),
) -> Vec<ThreadCmd> {
    let (session, server) = pair_session(Duration::from_secs(5));
    let serve = thread::spawn(move || {
        let mut writer = &server;
        let mut sent = Vec::new();
        for line in BufReader::new(&server).lines() {
            let frame = decode_frame::<ClientMsg>(&line.unwrap()).unwrap();
            let reply = match &frame.body {
                ClientMsg::Thread(cmd) => {
                    sent.push(cmd.clone());
                    reply_thread(cmd, sent.len())
                }
                ClientMsg::Watch { .. } => ServerMsg::Done {
                    message: String::new(),
                },
                ClientMsg::Status { .. } => status_reply(),
                _ => ServerMsg::Done {
                    message: "ok".into(),
                },
            };
            writer
                .write_all(encode_frame(frame.id, &reply).as_bytes())
                .unwrap();
        }
        sent
    });
    drive(&session);
    drop(session);
    serve.join().unwrap()
}

#[test]
fn surf_sends_a_switch_to_the_earlier_thread() {
    let sent = run_surf(
        |_, _| ServerMsg::Done {
            message: "attached".into(),
        },
        |session| {
            for line in [
                "/thread switch a",
                "/thread switch b",
                "/thread surf",
                "/thread surf",
            ] {
                assert_eq!(handle(session, line).unwrap(), Flow::Continue);
            }
        },
    );
    assert_eq!(sent, [switch("a"), switch("b"), switch("a"), switch("b")]);
}

#[test]
fn surf_to_main_sends_main() {
    let sent = run_surf(
        |_, _| ServerMsg::Done {
            message: "attached".into(),
        },
        |session| {
            for line in ["/thread switch a", "/thread surf", "/thread surf"] {
                assert_eq!(handle(session, line).unwrap(), Flow::Continue);
            }
        },
    );
    assert_eq!(sent, [switch("a"), ThreadCmd::Main, switch("a")]);
}

#[test]
fn a_refused_surf_keeps_both_places() {
    let mut refused_err = false;
    let sent = run_surf(
        |_, step| {
            if step == 3 {
                ServerMsg::Error {
                    message: "thread a is parked".into(),
                }
            } else {
                ServerMsg::Done {
                    message: "attached".into(),
                }
            }
        },
        |session| {
            assert_eq!(handle(session, "/thread switch a").unwrap(), Flow::Continue);
            assert_eq!(handle(session, "/thread switch b").unwrap(), Flow::Continue);
            refused_err = handle(session, "/thread surf").is_err();
            assert_eq!(handle(session, "/thread surf").unwrap(), Flow::Continue);
            assert_eq!(handle(session, "/thread surf").unwrap(), Flow::Continue);
        },
    );
    assert_eq!(
        sent,
        [
            switch("a"),
            switch("b"),
            switch("a"),
            switch("a"),
            switch("b"),
        ]
    );
    assert!(refused_err);
}

#[test]
fn surf_still_works_after_a_reconnect() {
    let sent = run_surf(
        |_, _| ServerMsg::Done {
            message: "attached".into(),
        },
        |session| {
            assert_eq!(handle(session, "/thread switch a").unwrap(), Flow::Continue);
            assert_eq!(handle(session, "/thread switch b").unwrap(), Flow::Continue);
            lock(&session.stream).thread_unsure = true;
            assert_eq!(handle(session, "/thread surf").unwrap(), Flow::Continue);
        },
    );
    assert_eq!(sent, [switch("a"), switch("b"), switch("b"), switch("a")]);
}

#[test]
fn surf_after_a_fall_back_skips_the_lost_thread() {
    let sent = run_surf(
        |_, step| {
            if step == 3 {
                ServerMsg::Error {
                    message: "no thread b".into(),
                }
            } else {
                ServerMsg::Done {
                    message: "attached".into(),
                }
            }
        },
        |session| {
            assert_eq!(handle(session, "/thread switch a").unwrap(), Flow::Continue);
            assert_eq!(handle(session, "/thread switch b").unwrap(), Flow::Continue);
            lock(&session.stream).thread_unsure = true;
            assert_eq!(handle(session, "/thread surf").unwrap(), Flow::Continue);
            assert_eq!(handle(session, "/thread surf").unwrap(), Flow::Continue);
        },
    );
    assert_eq!(
        sent,
        [
            switch("a"),
            switch("b"),
            switch("b"),
            ThreadCmd::Main,
            switch("a"),
        ]
    );
}

#[test]
fn surf_after_close_skips_the_closed_thread() {
    let sent = run_surf(
        |cmd, _| match cmd {
            ThreadCmd::Close { .. } => ServerMsg::CloseAsk {
                name: ThreadLabel::parse("b").unwrap(),
                thread: ThreadId::parse("t2").unwrap(),
                auto: AutoMode::Merge,
                id: close_id(),
            },
            _ => ServerMsg::Done {
                message: "ok".into(),
            },
        },
        |session| {
            assert_eq!(handle(session, "/thread switch a").unwrap(), Flow::Continue);
            assert_eq!(handle(session, "/thread switch b").unwrap(), Flow::Continue);
            assert!(matches!(
                session.request_close(Ok(None)).unwrap(),
                close::Closed::Offer { .. }
            ));
            assert!(session
                .send_settle(&ThreadId::parse("t2").unwrap(), close_id(), Consent::Yes)
                .unwrap()
                .is_some());
            assert_eq!(handle(session, "/thread surf").unwrap(), Flow::Continue);
        },
    );
    assert_eq!(
        sent,
        [
            switch("a"),
            switch("b"),
            ThreadCmd::Close {
                name: thread_name("b"),
                auto: None,
            },
            ThreadCmd::Settle {
                name: thread_name("t2"),
                id: close_id(),
                consent: Consent::Yes,
            },
            switch("a"),
        ]
    );
}

#[test]
fn a_hand_back_stores_both_places_of_the_pane() {
    let pane_trail = Trail::new(None, Some(Place::Thread(thread_name("side"))));
    let offline = Trail::new(
        Some(thread_name("a")),
        Some(Place::Thread(thread_name("b"))),
    );
    let sent = run_surf(
        |_, _| ServerMsg::Done {
            message: "attached".into(),
        },
        |session| {
            session.hand_back(pane_trail.clone(), true);
            assert_eq!(session.trail(), pane_trail);
            session.hand_back(offline.clone(), false);
            assert_eq!(session.trail(), offline);
        },
    );
    assert_eq!(sent, [ThreadCmd::Main]);
}

#[test]
fn a_refused_hand_back_keeps_the_session_pair() {
    let original = Trail::new(Some(thread_name("a")), Some(Place::Main));
    let pane_trail = Trail::new(
        Some(thread_name("ghost")),
        Some(Place::Thread(thread_name("a"))),
    );
    let sent = run_surf(
        |_, _| ServerMsg::Error {
            message: "no thread ghost".into(),
        },
        |session| {
            session.set_trail(original.clone());
            session.hand_back(pane_trail, true);
            assert_eq!(session.trail(), original);
        },
    );
    assert_eq!(sent, [switch("ghost")]);
}
