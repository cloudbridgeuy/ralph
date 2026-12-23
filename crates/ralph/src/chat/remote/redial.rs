use super::idle::{idle_step, lock, Ended, IdleStep, Wire};
use super::liveness::replay_after_hello;
use super::{
    dial_step, error_kind, greet, read_caught_up, DialStep, Loss, Reattach, RemoteSession,
    DIAL_DELAY_CAP, DIAL_FIRST_DELAY, SHUTTING_DOWN,
};
use crate::signal;
use ralph_core::chat_pair::{PairRole, PairSeat};
use ralph_core::chat_thread::ThreadRef;
use ralph_core::serve_access::ConnectTarget;
use ralph_core::serve_event_log::{EventSeq, LivenessConfig, ServeId};
use ralph_server::chat::serve_proto::{
    catch_up, encode_frame, ClientMsg, ServerMsg, Standing, ThreadCmd,
};
use std::error::Error;
use std::iter::once;
use std::mem::{replace, take};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

const DIAL_LIMIT: Duration = Duration::from_secs(5);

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

pub(super) fn dial_delay(failures: u32) -> Duration {
    DIAL_FIRST_DELAY
        .saturating_mul(2u32.saturating_pow(failures))
        .min(DIAL_DELAY_CAP)
}

pub(super) fn after_end(ended: &Ended, now: Instant) -> Redial {
    match ended {
        Ended::ServeClosed => Redial::Due {
            at: now,
            failures: 0,
        },
        Ended::Failed(_) => Redial::GaveUp,
    }
}

pub(super) fn next_step(redial: &Redial, now: Instant) -> RedialStep {
    match redial {
        Redial::Due { at, .. } if now >= *at => RedialStep::Spawn,
        _ => RedialStep::Wait,
    }
}

pub(super) fn retry_after(failures: u32, now: Instant) -> Redial {
    Redial::Due {
        at: now + dial_delay(failures),
        failures: failures.saturating_add(1),
    }
}

pub(super) fn failed(error: &(dyn Error + 'static)) -> Failed {
    match error_kind(error).map(|kind| dial_step(kind, 0)) {
        Some(DialStep::Retry(_)) => Failed::Retry,
        _ => Failed::Stop(error.to_string()),
    }
}

fn dial_once(
    target: &ConnectTarget,
    prev: Option<(ServeId, EventSeq)>,
    liveness: LivenessConfig,
    stop: impl Fn() -> bool,
) -> Result<Option<Dialed>, Box<dyn Error>> {
    let Some(mut wire) = greet(target, &stop)? else {
        return Ok(None);
    };
    wire.liveness = liveness;
    let Some(mut before) = replay_after_hello(&mut wire, prev, 2, &stop)? else {
        return Ok(None);
    };
    wire.send(&encode_frame(3, &ClientMsg::Standing))?;
    while !stop() {
        match wire.next()? {
            Some(ServerMsg::Standing(standing)) => {
                return Ok(Some(Dialed {
                    wire,
                    before,
                    standing,
                }))
            }
            Some(ServerMsg::Error { message }) => return Err(message.into()),
            Some(msg) => before.push(msg),
            None => {}
        }
    }
    Ok(None)
}

fn dial_in_background(
    target: ConnectTarget,
    prev: Option<(ServeId, EventSeq)>,
    liveness: LivenessConfig,
) -> Receiver<Landed> {
    let (sender, landed) = mpsc::channel();
    thread::spawn(move || {
        let deadline = Instant::now() + DIAL_LIMIT;
        let result = match dial_once(&target, prev, liveness, || Instant::now() >= deadline) {
            Ok(Some(dialed)) => Ok(dialed),
            Ok(None) => Err(Failed::Retry),
            Err(error) => Err(failed(&*error)),
        };
        let _ = sender.send(result);
    });
    landed
}

fn land(wire: &mut Wire, dialed: Dialed) -> Vec<IdleStep> {
    wire.replace(dialed.wire);
    wire.thread_unsure = true;
    for msg in &dialed.before {
        wire.hear(msg);
    }
    let missed = catch_up(wire.heard(), &dialed.standing);
    for item in &missed {
        wire.hear_caught_up(item);
    }
    once(IdleStep::Reconnected)
        .chain(
            dialed
                .before
                .into_iter()
                .map(|msg| idle_step(Ok(Some(msg)))),
        )
        .chain(
            missed
                .iter()
                .map(|item| IdleStep::Show(read_caught_up(item))),
        )
        .collect()
}

pub(super) fn tick(wire: &mut Wire, target: &ConnectTarget, now: Instant) -> Vec<IdleStep> {
    let mut steps = wire.drain_idle();
    if !matches!(steps.last(), Some(IdleStep::End(_))) {
        if let Some(ended) = wire.end_on_bar_timeout(now) {
            steps.push(ended);
        }
    }
    if let Some(IdleStep::End(ended)) = steps.last() {
        wire.redial = after_end(ended, now);
    }
    let current = replace(&mut wire.redial, Redial::Off);
    wire.redial = match (next_step(&current, now), current) {
        (_, Redial::InFlight { failures, landed }) => match landed.try_recv() {
            Err(TryRecvError::Empty) => Redial::InFlight { failures, landed },
            Ok(Ok(dialed)) => {
                steps.extend(land(wire, dialed));
                Redial::Off
            }
            Ok(Err(Failed::Stop(reason))) => {
                steps.push(IdleStep::GaveUp(reason));
                Redial::GaveUp
            }
            Ok(Err(Failed::Retry)) | Err(TryRecvError::Disconnected) => retry_after(failures, now),
        },
        (RedialStep::Spawn, Redial::Due { failures, .. }) => {
            let prev = wire.serve_id.map(|id| (id, wire.last_seq));
            Redial::InFlight {
                failures,
                landed: dial_in_background(target.clone(), prev, wire.liveness),
            }
        }
        (_, other) => other,
    };
    steps
}

fn fell_back_line(name: &ThreadRef, refused: Option<&str>) -> String {
    match refused {
        Some(reason) => {
            let reason = reason.strip_suffix('.').unwrap_or(reason);
            format!("cannot return to thread {name}: {reason}. Now on main.")
        }
        None => format!("thread {name} is not open, now on main. /thread open {name} opens it"),
    }
}

impl RemoteSession {
    pub(super) fn reattach(
        &self,
        stop: impl Fn() -> bool,
    ) -> Result<Option<Reattach>, Box<dyn Error>> {
        let result = self.reattach_inner(stop);
        if matches!(result, Ok(Some(_))) {
            self.refresh_web();
        } else if !matches!(&result, Err(error) if error.is::<Loss>()) {
            self.web.borrow_mut().stop();
        }
        result
    }

    pub(super) fn claim_pair(&self, stop: impl Fn() -> bool) -> Result<Option<()>, Box<dyn Error>> {
        let Some(id) = self.pair.clone() else {
            return Ok(Some(()));
        };
        let seat = PairSeat {
            id,
            role: PairRole::Prompt,
        };
        let claim = ClientMsg::Claim {
            seat,
            pane: self.pane,
        };
        match self.ask_until(&claim, stop)? {
            None => Ok(None),
            Some(ServerMsg::Error { message }) => Err(message.into()),
            Some(_) => Ok(Some(())),
        }
    }

    fn reattach_inner(&self, stop: impl Fn() -> bool) -> Result<Option<Reattach>, Box<dyn Error>> {
        if self.claim_pair(&stop)?.is_none() {
            return Ok(None);
        }
        let Some(name) = self.attached.borrow().clone() else {
            return Ok(Some(Reattach::Restored));
        };
        let switch = ClientMsg::Thread(ThreadCmd::Switch { name: name.clone() });
        match self.ask_until(&switch, &stop)? {
            None => return Ok(None),
            Some(ServerMsg::Error { message }) if message == SHUTTING_DOWN => {
                return Err(Loss::Unsent.into());
            }
            Some(ServerMsg::Error { message }) => {
                return self.fall_back(&name, Some(&message), stop);
            }
            Some(_) => {}
        }
        let status = ClientMsg::Status {
            thread: Some(name.clone()),
        };
        match self.ask_until(&status, &stop)? {
            None => Ok(None),
            Some(ServerMsg::Status { turns, .. }) => {
                self.turns.set(turns);
                Ok(Some(Reattach::Restored))
            }
            Some(ServerMsg::Error { .. }) => self.fall_back(&name, None, stop),
            Some(_) => Err("ralph serve did not answer the status request".into()),
        }
    }

    fn fall_back(
        &self,
        name: &ThreadRef,
        refused: Option<&str>,
        stop: impl Fn() -> bool,
    ) -> Result<Option<Reattach>, Box<dyn Error>> {
        let main = ClientMsg::Thread(ThreadCmd::Main);
        if self.ask_until(&main, &stop)?.is_none() {
            return Ok(None);
        }
        self.set_trail(self.trail().dropped_to_main());
        self.printer.line(&fell_back_line(name, refused));
        Ok(Some(Reattach::FellBackToMain))
    }

    pub(super) fn settle_redial(&self) -> Result<Option<Reattach>, Box<dyn Error>> {
        let unsure = take(&mut lock(&self.stream).thread_unsure);
        match unsure {
            true => self.reattach(signal::is_terminated),
            false => Ok(Some(Reattach::Restored)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{pair_session, refused_hello};
    use super::super::{handle, Flow};
    use super::*;
    use ralph_core::program_status::{Report, State};
    use ralph_server::chat::serve_proto::{decode_frame, SendTarget};
    use std::io::{self, BufRead, BufReader, Write};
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
    fn a_refused_thread_line_gives_the_reason_and_says_now_on_main() {
        let name = ThreadRef::parse("t1").unwrap();
        assert_eq!(
            fell_back_line(&name, Some("thread t1 is closing")),
            "cannot return to thread t1: thread t1 is closing. Now on main."
        );
    }

    #[test]
    fn a_reason_that_ends_with_a_period_gets_no_second_one() {
        let name = ThreadRef::parse("t1").unwrap();
        assert_eq!(
            fell_back_line(&name, Some("no thread t1; `ralph thread ls` lists them.")),
            "cannot return to thread t1: no thread t1; `ralph thread ls` lists them. Now on main."
        );
    }

    #[test]
    fn a_not_live_thread_line_is_unchanged() {
        let name = ThreadRef::parse("t1").unwrap();
        assert_eq!(
            fell_back_line(&name, None),
            "thread t1 is not open, now on main. /thread open t1 opens it"
        );
    }

    #[test]
    fn a_draining_hello_in_the_idle_redial_retries() {
        assert_eq!(failed(&*refused_hello()), Failed::Retry);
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

    fn typed_after_an_idle_redial(refusal: Option<&str>, lines: &[&str]) -> Vec<ClientMsg> {
        let (session, server) = pair_session(Duration::from_millis(20));
        *session.attached.borrow_mut() = ThreadRef::parse("side").ok();
        lock(&session.stream).thread_unsure = true;
        let refusal = refusal.map(str::to_string);
        let done = || ServerMsg::Done {
            message: "attached".into(),
        };
        let switched = move || match &refusal {
            Some(message) => ServerMsg::Error {
                message: message.clone(),
            },
            None => done(),
        };
        let serve = thread::spawn(move || {
            let mut writer = &server;
            let mut asked = Vec::new();
            for line in BufReader::new(&server).lines() {
                let frame = decode_frame::<ClientMsg>(&line.unwrap()).unwrap();
                let reply = match &frame.body {
                    ClientMsg::Thread(ThreadCmd::Switch { .. }) => switched(),
                    ClientMsg::Status { .. } => ServerMsg::Status {
                        report: Report {
                            state: State::Idle,
                            msg: None,
                        },
                        unread: 0,
                        blocked: Vec::new(),
                        turns: 1,
                        stage: 0,
                        bar: None,
                    },
                    ClientMsg::Send { .. } => ServerMsg::TurnDone,
                    _ => done(),
                };
                writer
                    .write_all(encode_frame(frame.id, &reply).as_bytes())
                    .unwrap();
                asked.push(frame.body);
            }
            asked
        });
        for line in lines {
            assert_eq!(handle(&session, line).unwrap(), Flow::Continue);
        }
        drop(session);
        serve.join().unwrap()
    }

    fn switch_to_side() -> ClientMsg {
        ClientMsg::Thread(ThreadCmd::Switch {
            name: ThreadRef::parse("side").unwrap(),
        })
    }

    fn sent(text: &str) -> ClientMsg {
        ClientMsg::Send {
            target: SendTarget::Attached,
            text: text.into(),
        }
    }

    #[test]
    fn a_line_typed_for_a_lost_thread_does_not_run_on_main() {
        assert_eq!(
            typed_after_an_idle_redial(Some("no thread side"), &["for side", "for main"]),
            [
                switch_to_side(),
                ClientMsg::Thread(ThreadCmd::Main),
                sent("for main"),
            ]
        );
    }

    #[test]
    fn a_command_typed_for_a_lost_thread_does_not_run_on_main() {
        assert_eq!(
            typed_after_an_idle_redial(Some("no thread side"), &["/thread park other"]),
            [switch_to_side(), ClientMsg::Thread(ThreadCmd::Main)]
        );
    }

    #[test]
    fn a_line_typed_after_a_restored_thread_is_sent_once() {
        let status = ClientMsg::Status {
            thread: ThreadRef::parse("side").ok(),
        };
        assert_eq!(
            typed_after_an_idle_redial(None, &["for side"]),
            [switch_to_side(), status, sent("for side")]
        );
    }

    mod socket {
        use super::super::super::idle::{Ended, IdleStep, Wire};
        use super::super::super::read_push;
        use super::super::super::tests::{at, pair_session, BIGGER_THAN_ANY_SOCKET_BUFFER};
        use super::super::tick;
        use ralph_core::chat_thread::ThreadRef;
        use ralph_core::serve_access::ConnectTarget;
        use ralph_core::serve_event_log::EventSeq;
        use ralph_core::worker::{BlockedContent, PermissionOption, WorkerId};
        use ralph_server::chat::serve_proto::{
            decode_frame, encode_frame, ClientMsg, Covered, PushEvent, ServerMsg, Standing,
            StandingBlock, ThreadCmd, VERSION,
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
            ServerMsg::Push {
                seq: EventSeq(1),
                event: PushEvent::Blocked {
                    thread: None,
                    label: None,
                    worker: WorkerId::parse(worker).unwrap(),
                    content: Some(content),
                },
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
                    vec![encode_frame(
                        frame_id,
                        &ralph_server::chat::serve_proto::hello_reply(VERSION),
                    )]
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

        fn shown_after_redial(wire: &Mutex<Wire>, socket: &ConnectTarget) -> Vec<String> {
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
            let shown = shown_after_redial(&wire, &at(&socket));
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
            let shown = shown_after_redial(&wire, &at(&socket));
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
            let shown = shown_after_redial(&wire, &at(&socket));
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
                let steps = tick(&mut wire, &at(&socket), started);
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
                tick(&mut wire, &at(&socket), Instant::now());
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
                tick(&mut wire, &at(&socket), Instant::now());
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
            session.target = at(&socket);
            let (serve, standing_sent) =
                answer_one_dial(listener, Vec::new(), standing(Vec::new()));
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut answered = false;
            while !answered && Instant::now() < deadline {
                tick(
                    &mut session.stream.lock().unwrap(),
                    &at(&socket),
                    Instant::now(),
                );
                answered = standing_sent.try_recv().is_ok();
                thread::sleep(PACE);
            }
            let land = Instant::now() + Duration::from_millis(200);
            while Instant::now() < land {
                tick(
                    &mut session.stream.lock().unwrap(),
                    &at(&socket),
                    Instant::now(),
                );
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
