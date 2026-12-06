#![cfg_attr(not(test), expect(dead_code, reason = "wired in C3 (GUZ-1999)"))]

use super::idle::{Ended, IdleStep, Wire};
use super::RemoteSession;
use ralph_server::chat::serve_proto::{ServerMsg, Standing};
use std::error::Error;
use std::path::Path;
use std::sync::mpsc::Receiver;
use std::time::Instant;

#[cfg_attr(test, expect(dead_code, reason = "wired in C3 (GUZ-1999)"))]
pub(super) enum Redial {
    Off,
    Due {
        at: Instant,
        failures: u32,
    },
    InFlight {
        failures: u32,
        landed: Receiver<Landed>,
    },
    GaveUp,
}

#[cfg_attr(test, expect(dead_code, reason = "wired in C3 (GUZ-1999)"))]
pub(super) struct Dialed {
    pub(super) wire: Wire,
    pub(super) before: Vec<ServerMsg>,
    pub(super) standing: Standing,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Failed {
    Retry,
    Stop(String),
}

pub(super) type Landed = Result<Dialed, Failed>;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum RedialStep {
    Wait,
    Spawn,
}

pub(super) fn after_end(_ended: &Ended, _now: Instant) -> Redial {
    Redial::GaveUp
}

pub(super) fn next_step(_redial: &Redial, _now: Instant) -> RedialStep {
    RedialStep::Wait
}

pub(super) fn retry_after(_failures: u32, _now: Instant) -> Redial {
    Redial::GaveUp
}

pub(super) fn failed(_error: &(dyn Error + 'static)) -> Failed {
    Failed::Retry
}

pub(super) fn tick(_wire: &mut Wire, _socket: &Path, _now: Instant) -> Vec<IdleStep> {
    Vec::new()
}

impl RemoteSession {
    pub(super) fn settle_redial(&self) -> Result<(), Box<dyn Error>> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::Loss;
    use super::*;
    use std::io;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn an_ended_wire_starts_one_dial_at_once() {
        let now = Instant::now();
        let redial = after_end(&Ended::ServeClosed, now);
        assert_eq!(next_step(&redial, now), RedialStep::Spawn);
        let broken = after_end(&Ended::Failed("bad frame".into()), now);
        assert_eq!(next_step(&broken, now), RedialStep::Wait);
    }

    #[test]
    fn no_second_dial_starts_while_one_is_in_flight() {
        let now = Instant::now();
        let (_sender, landed) = mpsc::channel();
        let in_flight = Redial::InFlight {
            failures: 0,
            landed,
        };
        assert_eq!(
            next_step(&in_flight, now + Duration::from_secs(60)),
            RedialStep::Wait
        );
    }

    #[test]
    fn a_failed_dial_waits_longer_each_time_up_to_five_seconds() {
        let now = Instant::now();
        let waits: Vec<u128> = (0..7)
            .map(|failures| match retry_after(failures, now) {
                Redial::Due { at, failures: next } if next == failures + 1 => {
                    at.duration_since(now).as_millis()
                }
                _ => 0,
            })
            .collect();
        assert_eq!(waits, [250, 500, 1000, 2000, 4000, 5000, 5000]);
        let later = retry_after(0, now);
        assert_eq!(next_step(&later, now), RedialStep::Wait);
        assert_eq!(
            next_step(&later, now + Duration::from_millis(250)),
            RedialStep::Spawn
        );
    }

    #[test]
    fn a_dial_that_fails_for_good_stops_until_the_next_command() {
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        assert_eq!(failed(&denied), Failed::Stop(denied.to_string()));
        for kind in [io::ErrorKind::NotFound, io::ErrorKind::ConnectionRefused] {
            assert_eq!(failed(&io::Error::from(kind)), Failed::Retry, "{kind:?}");
        }
        assert_eq!(failed(&Loss::Unanswered), Failed::Retry);
        let far = Instant::now() + Duration::from_secs(3600);
        assert_eq!(next_step(&Redial::GaveUp, far), RedialStep::Wait);
    }

    mod socket {
        use super::super::super::idle::{Ended, IdleStep, Wire};
        use super::super::super::read_push;
        use super::super::super::tests::{pair_session, BIGGER_THAN_ANY_SOCKET_BUFFER};
        use super::super::tick;
        use ralph_core::chat_thread::ThreadRef;
        use ralph_core::worker::{BlockedContent, PermissionOption, WorkerId};
        use ralph_server::chat::serve_proto::{
            decode_frame, encode_frame, ClientMsg, Covered, ServerMsg, Standing, StandingBlock,
            ThreadCmd, VERSION,
        };
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::{UnixListener, UnixStream};
        use std::path::{Path, PathBuf};
        use std::sync::mpsc::{self, Receiver};
        use std::sync::{Arc, Mutex};
        use std::thread::{self, JoinHandle};
        use std::time::{Duration, Instant};
        use tempfile::TempDir;

        const PACE: Duration = Duration::from_millis(10);

        fn ask(request_id: &str, summary: &str) -> BlockedContent {
            BlockedContent {
                request_id: request_id.into(),
                tool: "Bash".into(),
                summary: summary.into(),
                options: vec![PermissionOption {
                    option_id: "allow_once".into(),
                    name: "Allow once".into(),
                    kind: "allow_once".into(),
                }],
                pending: Vec::new(),
            }
        }

        fn big() -> BlockedContent {
            ask("r0", &"x".repeat(BIGGER_THAN_ANY_SOCKET_BUFFER))
        }

        fn blocked(worker: &str, content: BlockedContent) -> ServerMsg {
            ServerMsg::Blocked {
                thread: None,
                label: None,
                worker: worker.into(),
                content: Some(content),
            }
        }

        fn standing(blocks: Vec<(&str, BlockedContent)>) -> Standing {
            Standing {
                covered: vec![Covered {
                    thread: None,
                    label: None,
                }],
                blocked: blocks
                    .into_iter()
                    .map(|(worker, content)| StandingBlock {
                        thread: None,
                        worker: WorkerId::parse(worker).unwrap(),
                        content,
                    })
                    .collect(),
                asks: Vec::new(),
            }
        }

        fn line_of(msg: &ServerMsg) -> String {
            read_push(msg).map(|push| push.line).unwrap_or_default()
        }

        fn serve_socket() -> (TempDir, UnixListener, PathBuf) {
            let dir = tempfile::tempdir().unwrap();
            let socket = dir.path().join("serve.sock");
            let listener = UnixListener::bind(&socket).unwrap();
            (dir, listener, socket)
        }

        fn cut_wire(listener: &UnixListener, socket: &Path) -> Wire {
            let stream = UnixStream::connect(socket).unwrap();
            drop(listener.accept().unwrap());
            Wire::new(stream)
        }

        fn accept_within(listener: &UnixListener, limit: Duration) -> Option<UnixStream> {
            listener.set_nonblocking(true).unwrap();
            let deadline = Instant::now() + limit;
            while Instant::now() < deadline {
                if let Ok((server, _)) = listener.accept() {
                    server.set_nonblocking(false).unwrap();
                    return Some(server);
                }
                thread::sleep(PACE);
            }
            None
        }

        fn reply(
            frame_id: u64,
            body: &ClientMsg,
            before: &[ServerMsg],
            standing: &Standing,
        ) -> Vec<String> {
            match body {
                ClientMsg::Hello { .. } => {
                    vec![encode_frame(frame_id, &ServerMsg::Hello { proto: VERSION })]
                }
                ClientMsg::Standing => before
                    .iter()
                    .map(|push| encode_frame(0, push))
                    .chain([encode_frame(
                        frame_id,
                        &ServerMsg::Standing(standing.clone()),
                    )])
                    .collect(),
                _ => vec![encode_frame(
                    frame_id,
                    &ServerMsg::Error {
                        message: "not in this test".into(),
                    },
                )],
            }
        }

        fn answer_one_dial(
            listener: UnixListener,
            before: Vec<ServerMsg>,
            standing: Standing,
        ) -> (JoinHandle<Vec<ClientMsg>>, Receiver<()>) {
            let (answered, standing_sent) = mpsc::channel();
            let serve = thread::spawn(move || {
                let Some(server) = accept_within(&listener, Duration::from_secs(5)) else {
                    return Vec::new();
                };
                server
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut writer = &server;
                let mut reader = BufReader::new(&server);
                let mut asked = Vec::new();
                let mut line = String::new();
                while let Ok(1..) = reader.read_line(&mut line) {
                    let Ok(frame) = decode_frame::<ClientMsg>(line.trim_end()) else {
                        break;
                    };
                    line.clear();
                    for out in reply(frame.id, &frame.body, &before, &standing) {
                        let _ = writer.write_all(out.as_bytes());
                    }
                    if frame.body == ClientMsg::Standing {
                        let _ = answered.send(());
                    }
                    asked.push(frame.body);
                }
                asked
            });
            (serve, standing_sent)
        }

        fn shown_after_redial(wire: &Mutex<Wire>, socket: &Path) -> Vec<String> {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut shown = Vec::new();
            let mut settled_at = None;
            while Instant::now() < settled_at.unwrap_or(deadline) {
                let steps = tick(&mut wire.lock().unwrap(), socket, Instant::now());
                for step in steps {
                    if let IdleStep::Show(push) = step {
                        shown.push(push.line);
                    }
                }
                if !shown.is_empty() && settled_at.is_none() {
                    settled_at = Some(Instant::now() + Duration::from_millis(200));
                }
                thread::sleep(PACE);
            }
            shown
        }

        fn hello() -> ClientMsg {
            ClientMsg::Hello { proto: VERSION }
        }

        #[test]
        fn an_idle_client_cut_by_serve_shows_a_later_block_without_a_command() {
            let (_dir, listener, socket) = serve_socket();
            let wire = Mutex::new(cut_wire(&listener, &socket));
            wire.lock().unwrap().hear(&blocked("w0", big()));
            let later = standing(vec![("w0", big()), ("w1", ask("r1", "ls"))]);
            let (serve, _) = answer_one_dial(listener, Vec::new(), later);
            let shown = shown_after_redial(&wire, &socket);
            assert_eq!(shown, vec![line_of(&blocked("w1", ask("r1", "ls")))]);
            assert_eq!(serve.join().unwrap(), vec![hello(), ClientMsg::Standing]);
        }

        #[test]
        fn an_idle_redial_does_not_repeat_a_block_already_heard() {
            let (_dir, listener, socket) = serve_socket();
            let wire = Mutex::new(cut_wire(&listener, &socket));
            wire.lock().unwrap().hear(&blocked("w0", big()));
            wire.lock().unwrap().hear(&blocked("w1", ask("r1", "ls")));
            let later = standing(vec![
                ("w0", big()),
                ("w1", ask("r1", "ls")),
                ("w2", ask("r2", "rm")),
            ]);
            let (serve, _) = answer_one_dial(listener, Vec::new(), later);
            let shown = shown_after_redial(&wire, &socket);
            assert_eq!(shown, vec![line_of(&blocked("w2", ask("r2", "rm")))]);
            assert_eq!(serve.join().unwrap(), vec![hello(), ClientMsg::Standing]);
        }

        #[test]
        fn a_push_before_the_standing_reply_is_shown_once() {
            let (_dir, listener, socket) = serve_socket();
            let wire = Mutex::new(cut_wire(&listener, &socket));
            wire.lock().unwrap().hear(&blocked("w0", big()));
            let pushed = || blocked("w3", ask("r3", "cat"));
            let later = standing(vec![("w0", big()), ("w3", ask("r3", "cat"))]);
            let (serve, _) = answer_one_dial(listener, vec![pushed()], later);
            let shown = shown_after_redial(&wire, &socket);
            assert_eq!(shown, vec![line_of(&pushed())]);
            assert_eq!(serve.join().unwrap(), vec![hello(), ClientMsg::Standing]);
        }

        #[test]
        fn a_hung_serve_never_blocks_the_idle_tick() {
            let (_dir, listener, socket) = serve_socket();
            let mut wire = cut_wire(&listener, &socket);
            listener.set_nonblocking(true).unwrap();
            let mut held = None;
            let mut closed = 0;
            let mut slowest = Duration::ZERO;
            let end = Instant::now() + Duration::from_millis(300);
            while Instant::now() < end {
                let started = Instant::now();
                let steps = tick(&mut wire, &socket, started);
                slowest = slowest.max(started.elapsed());
                closed += steps
                    .iter()
                    .filter(|step| matches!(step, IdleStep::End(Ended::ServeClosed)))
                    .count();
                if held.is_none() {
                    held = listener.accept().ok();
                }
                thread::sleep(PACE);
            }
            assert!(
                slowest < Duration::from_millis(20),
                "slowest tick {slowest:?}"
            );
            assert_eq!((closed, held.is_some()), (1, true));
        }

        #[test]
        fn a_dial_that_lands_after_a_command_reconnected_is_dropped() {
            let (_dir, listener, socket) = serve_socket();
            let mut wire = cut_wire(&listener, &socket);
            listener.set_nonblocking(true).unwrap();
            let deadline = Instant::now() + Duration::from_secs(1);
            let mut late = None;
            while late.is_none() && Instant::now() < deadline {
                tick(&mut wire, &socket, Instant::now());
                late = listener.accept().ok().map(|(server, _)| server);
                thread::sleep(PACE);
            }
            let (command_end, command_serve) = UnixStream::pair().unwrap();
            command_serve
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            wire.replace(Wire::new(command_end));
            if let Some(late) = late {
                late.set_nonblocking(false).unwrap();
                late.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut reader = BufReader::new(&late);
                let mut writer = &late;
                let landed = standing(Vec::new());
                let mut line = String::new();
                while let Ok(1..) = reader.read_line(&mut line) {
                    let Ok(frame) = decode_frame::<ClientMsg>(line.trim_end()) else {
                        break;
                    };
                    line.clear();
                    for out in reply(frame.id, &frame.body, &[], &landed) {
                        let _ = writer.write_all(out.as_bytes());
                    }
                    if frame.body == ClientMsg::Standing {
                        break;
                    }
                }
            }
            let settle = Instant::now() + Duration::from_millis(300);
            while Instant::now() < settle {
                tick(&mut wire, &socket, Instant::now());
                thread::sleep(PACE);
            }
            let probe = encode_frame(9, &ClientMsg::Standing);
            wire.send(&probe).unwrap();
            let mut got = String::new();
            BufReader::new(&command_serve).read_line(&mut got).unwrap();
            assert_eq!(got, probe);
        }

        #[test]
        fn a_command_after_an_idle_redial_switches_to_the_attached_thread_first() {
            let (_dir, listener, socket) = serve_socket();
            let (mut session, _pair) = pair_session(Duration::from_millis(20));
            let side = ThreadRef::parse("side").unwrap();
            *session.attached.borrow_mut() = Some(side.clone());
            session.stream = Arc::new(Mutex::new(cut_wire(&listener, &socket)));
            session.socket = socket.clone();
            let (serve, standing_sent) =
                answer_one_dial(listener, Vec::new(), standing(Vec::new()));
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut answered = false;
            while !answered && Instant::now() < deadline {
                tick(&mut session.stream.lock().unwrap(), &socket, Instant::now());
                answered = standing_sent.try_recv().is_ok();
                thread::sleep(PACE);
            }
            let land = Instant::now() + Duration::from_millis(200);
            while Instant::now() < land {
                tick(&mut session.stream.lock().unwrap(), &socket, Instant::now());
                thread::sleep(PACE);
            }
            session.settle_redial().unwrap();
            let asked = serve.join().unwrap();
            assert_eq!(
                asked.get(2),
                Some(&ClientMsg::Thread(ThreadCmd::Switch { name: side })),
                "asked: {asked:?}"
            );
        }
    }
}
