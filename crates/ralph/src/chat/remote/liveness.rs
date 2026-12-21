use super::catch_up::Missed;
use super::deliver::Reconnected;
use super::idle::{lock, Wire};
use super::{across_attempts, dial, greet, read_push, ring, wait_step};
use super::{Dialed, Loss, RemoteSession, WaitStep};
use crate::chat::mute::Alerts;
use ralph_core::cancel::CancelToken;
use ralph_core::serve_event_log::{EventSeq, PingToken, ReplayOutcome, ServeId};
use ralph_server::chat::serve_proto::{encode_frame, ClientMsg, ServerMsg};
use ralph_server::warn::warn_if_err;
use std::error::Error;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub(super) const PING_ID: u64 = u64::MAX - 1;
pub(super) const TRUNCATED_NOTICE: &str =
    "earlier push events were not kept; current blocks synced";

impl RemoteSession {
    pub(super) fn read_frame_with_tick(
        &self,
        cancel: Option<(&CancelToken, &mut bool)>,
        terminated: impl Fn() -> bool,
        mut tick: impl FnMut(),
    ) -> Result<Option<ServerMsg>, Box<dyn Error>> {
        let mut cancel = cancel;
        lock(&self.stream).touch();
        loop {
            if terminated() {
                return Ok(None);
            }
            tick();
            self.quiet_spinner();
            let (read, expired) = {
                let mut wire = lock(&self.stream);
                let read = wire.next()?;
                let expired = read.is_none() && wire.liveness_expired(Instant::now());
                (read, expired)
            };
            if let Some(msg) = read {
                return Ok(Some(msg));
            }
            if expired {
                lock(&self.stream).mark_dead();
                return Err(Loss::Unanswered.into());
            }
            let (cancelled, sent) = match cancel.as_ref() {
                Some((token, sent)) => (token.is_cancelled(), **sent),
                None => (false, false),
            };
            match wait_step(terminated(), cancelled, sent) {
                WaitStep::Exit => return Ok(None),
                WaitStep::SendCancel => {
                    if let Some((_, sent)) = cancel.as_mut() {
                        **sent = true;
                    }
                    warn_if_err(self.cancel_remote(), "Failed to cancel the turn");
                }
                WaitStep::Continue => {}
            }
        }
    }
}

pub(super) fn reconnect(remote: &RemoteSession) -> Result<Dialed<Reconnected>, Box<dyn Error>> {
    let mut fell_back = false;
    let (prev, liveness) = {
        let wire = lock(&remote.stream);
        (wire.serve_id.map(|id| (id, wire.last_seq)), wire.liveness)
    };
    dial(&remote.target, |stop| {
        let Some(mut wire) = greet(&remote.target, stop)? else {
            return Ok(None);
        };
        wire.liveness = liveness;
        let Some(replayed) = replay_after_hello(&mut wire, prev, 2, stop)? else {
            return Ok(None);
        };
        let mut combined: Vec<Missed> = replayed.into_iter().map(Missed::Frame).collect();
        lock(&remote.stream).replace(wire);
        let Some(reattach) = remote.reattach(stop)? else {
            return Ok(None);
        };
        let reattach = across_attempts(&mut fell_back, reattach);
        Ok(remote.missed(stop)?.map(|missed| {
            combined.extend(missed);
            (reattach, combined)
        }))
    })
}

pub(super) fn replay_after_hello(
    wire: &mut Wire,
    prev: Option<(ServeId, EventSeq)>,
    req_id: u64,
    stop: &dyn Fn() -> bool,
) -> Result<Option<Vec<ServerMsg>>, Box<dyn Error>> {
    let Some((prev_id, after)) = prev else {
        return Ok(Some(Vec::new()));
    };
    if wire.serve_id != Some(prev_id) {
        return Ok(Some(Vec::new()));
    }
    wire.last_seq = after;
    wire.touch();
    wire.send(&encode_frame(
        req_id,
        &ClientMsg::Replay {
            serve_id: prev_id,
            after,
        },
    ))?;
    let mut replayed = Vec::new();
    let mut live_buffer = Vec::new();
    while !stop() {
        let Some((id, msg)) = wire.next_envelope_filtered()? else {
            if wire.liveness_expired(Instant::now()) {
                return Err(Loss::Unanswered.into());
            }
            continue;
        };
        if id == req_id {
            match msg {
                ServerMsg::Push { seq, event } => {
                    if seq > wire.last_seq {
                        wire.last_seq = seq;
                        let push = ServerMsg::Push { seq, event };
                        wire.hear(&push);
                        replayed.push(push);
                    }
                }
                ServerMsg::ReplayEnd { head_seq, outcome } => {
                    wire.last_seq = wire.last_seq.max(head_seq);
                    if outcome == ReplayOutcome::Truncated {
                        replayed.push(ServerMsg::Notice {
                            text: TRUNCATED_NOTICE.to_string(),
                        });
                    }
                    drain_live_buffer(wire, live_buffer, &mut replayed);
                    return Ok(Some(replayed));
                }
                ServerMsg::Error { message } => return Err(message.into()),
                other => {
                    return Err(
                        format!("unexpected replay frame: {}", encode_frame(id, &other)).into(),
                    );
                }
            }
        } else if id == 0 {
            live_buffer.push(msg);
        }
    }
    Ok(None)
}

fn drain_live_buffer(wire: &mut Wire, live: Vec<ServerMsg>, out: &mut Vec<ServerMsg>) {
    for msg in live {
        if let ServerMsg::Push { seq, .. } = &msg {
            if *seq <= wire.last_seq {
                continue;
            }
            wire.last_seq = *seq;
        }
        wire.hear(&msg);
        out.push(msg);
    }
}

pub(super) fn send_ping(wire: &mut Wire) -> Result<(), Box<dyn Error>> {
    let token = wire.next_ping_token();
    wire.send(&encode_frame(PING_ID, &ClientMsg::Ping { token }))
}

pub(super) struct AskKeepalive {
    stop: Arc<(Mutex<bool>, Condvar)>,
    handle: Option<JoinHandle<Vec<ServerMsg>>>,
}

impl AskKeepalive {
    pub(super) fn start(stream: Arc<Mutex<Wire>>, alerts: Alerts) -> Self {
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let signal = Arc::clone(&stop);
        let handle = thread::spawn(move || keepalive_loop(stream, alerts, signal));
        Self {
            stop,
            handle: Some(handle),
        }
    }

    pub(super) fn finish(mut self) -> Vec<ServerMsg> {
        self.signal_stop();
        self.handle
            .take()
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default()
    }

    fn signal_stop(&self) {
        let (lock, cvar) = &*self.stop;
        *lock.lock().unwrap_or_else(PoisonError::into_inner) = true;
        cvar.notify_all();
    }
}

impl Drop for AskKeepalive {
    fn drop(&mut self) {
        self.signal_stop();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn keepalive_loop(
    stream: Arc<Mutex<Wire>>,
    alerts: Alerts,
    stop: Arc<(Mutex<bool>, Condvar)>,
) -> Vec<ServerMsg> {
    let mut buffered = Vec::new();
    let mut last_ping = Instant::now();
    let mut token = PingToken(1);
    let poll = {
        let mut wire = lock(&stream);
        wire.touch();
        wire.liveness.ping_interval.min(Duration::from_millis(50))
    };
    let (mutex, cvar) = &*stop;
    loop {
        let guard = mutex.lock().unwrap_or_else(PoisonError::into_inner);
        if *guard {
            break;
        }
        let (guard, _) = cvar
            .wait_timeout(guard, poll)
            .unwrap_or_else(PoisonError::into_inner);
        if *guard {
            break;
        }
        drop(guard);

        let mut wire = lock(&stream);
        if wire.liveness.ping_due(last_ping.elapsed()) {
            let frame = encode_frame(PING_ID, &ClientMsg::Ping { token });
            token = token.next();
            last_ping = Instant::now();
            if wire.send(&frame).is_err() {
                wire.mark_dead();
                break;
            }
        }
        if wire.reader.get_ref().set_nonblocking(true).is_err() {
            wire.mark_dead();
            break;
        }
        let mut dead = false;
        loop {
            match wire.next() {
                Ok(Some(msg)) => {
                    if let Some(push) = read_push(&msg) {
                        ring(&alerts, &push);
                    }
                    buffered.push(msg);
                }
                Ok(None) => break,
                Err(_) => {
                    dead = true;
                    break;
                }
            }
        }
        warn_if_err(
            wire.reader.get_ref().set_nonblocking(false),
            "Failed to restore socket blocking mode",
        );
        if dead || wire.liveness_expired(Instant::now()) {
            wire.mark_dead();
            break;
        }
    }
    buffered
}

#[cfg(test)]
mod tests {
    use super::super::idle::Wire;
    use super::super::tests::{at, pair_session};
    use super::super::{deliver, read_push, RemoteSession};
    use super::*;
    use ralph_core::serve_event_log::{LivenessConfig, ServeId};
    use ralph_core::worker::WorkerId;
    use ralph_server::chat::serve_proto::{
        decode_frame, encode_frame, hello_reply_with_identity, push_inbox_event, ClientMsg,
        PushEvent, ServerMsg, Standing, VERSION,
    };
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::mpsc;

    fn fast_liveness() -> LivenessConfig {
        LivenessConfig {
            heartbeat_interval: Duration::from_millis(40),
            ping_interval: Duration::from_millis(40),
            timeout: Duration::from_millis(150),
        }
    }

    #[test]
    fn dead_tunnel_mid_turn_triggers_redial_within_liveness_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("serve.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let serve_id = ServeId::new(1, 77);
        let (reconnected_tx, reconnected_rx) = mpsc::channel::<Instant>();

        let server = thread::spawn(move || {
            let (conn1, _) = listener.accept().unwrap();
            let mut r1 = BufReader::new(conn1.try_clone().unwrap());
            let mut line = String::new();
            r1.read_line(&mut line).unwrap();
            listener.set_nonblocking(true).unwrap();
            let deadline = Instant::now() + Duration::from_millis(450);
            let mut conn2 = None;
            while Instant::now() < deadline {
                if let Ok((stream, _)) = listener.accept() {
                    let _ = reconnected_tx.send(Instant::now());
                    stream.set_nonblocking(false).unwrap();
                    conn2 = Some(stream);
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            drop((r1, conn1));
            if let Some(mut conn2) = conn2 {
                let _ = conn2.set_read_timeout(Some(Duration::from_secs(2)));
                let mut r2 = BufReader::new(conn2.try_clone().unwrap());
                let mut l = String::new();
                while let Ok(1..) = r2.read_line(&mut l) {
                    let Ok(frame) = decode_frame::<ClientMsg>(l.trim_end()) else {
                        break;
                    };
                    l.clear();
                    let reply = match frame.body {
                        ClientMsg::Hello { .. } => {
                            hello_reply_with_identity(VERSION, None, serve_id, EventSeq::ZERO)
                        }
                        ClientMsg::Replay { .. } => ServerMsg::ReplayEnd {
                            head_seq: EventSeq::ZERO,
                            outcome: ReplayOutcome::Complete,
                        },
                        ClientMsg::Standing => ServerMsg::Standing(Standing::default()),
                        ClientMsg::Watch { .. } => ServerMsg::TurnDone,
                        _ => ServerMsg::Done {
                            message: "ok".into(),
                        },
                    };
                    let _ = conn2.write_all(encode_frame(frame.id, &reply).as_bytes());
                }
            }
        });

        let stream1 = UnixStream::connect(&socket).unwrap();
        stream1
            .set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        let (mut session, _unused) = pair_session(Duration::from_millis(20));
        let mut wire = Wire::new(stream1);
        wire.liveness = fast_liveness();
        wire.serve_id = Some(serve_id);
        session.target = at(&socket);
        session.stream = Arc::new(Mutex::new(wire));
        let _ = deliver(&session, "hello");
        drop(session);
        server.join().unwrap();
        assert!(
            reconnected_rx.try_recv().is_ok(),
            "dead tunnel mid-turn must trigger redial before silent socket is dropped"
        );
    }

    #[test]
    fn side_connection_ignores_interleaved_heartbeat_and_push_frames() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("serve.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(conn.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            line.clear();
            reader.read_line(&mut line).unwrap();
            let hello = hello_reply_with_identity(VERSION, None, ServeId::new(1, 2), EventSeq(3));
            let hb = ServerMsg::Heartbeat { seq: EventSeq(3) };
            let push = ServerMsg::Push {
                seq: EventSeq(4),
                event: PushEvent::Alert {
                    thread: None,
                    notice: "alert".into(),
                },
            };
            let done = ServerMsg::Done {
                message: "cancelled".into(),
            };
            for (id, msg) in [(1, hello), (0, hb), (0, push), (2, done)] {
                conn.write_all(encode_frame(id, &msg).as_bytes()).unwrap();
            }
        });
        let reply = RemoteSession::side(&at(&socket), &ClientMsg::Cancel { thread: None }).unwrap();
        server.join().unwrap();
        assert!(
            matches!(reply, ServerMsg::Done { ref message } if message == "cancelled"),
            "expected Done reply, got {}",
            encode_frame(0, &reply)
        );
    }

    #[test]
    fn live_client_ping_pong_keeps_wire_ask_open_past_liveness_timeout() {
        let (server, client) = UnixStream::pair().unwrap();
        server
            .set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        client
            .set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        let handle = thread::spawn(move || {
            crate::serve::liveness::run_wire_ask_for_test(server, Duration::from_millis(150))
        });

        let mut wire = Wire::new(client);
        wire.liveness = fast_liveness();
        let stream = Arc::new(Mutex::new(wire));
        loop {
            if let Ok(Some(ServerMsg::Ask { .. })) = lock(&stream).next() {
                break;
            }
        }
        let guard = AskKeepalive::start(Arc::clone(&stream), Alerts::off());
        thread::sleep(Duration::from_millis(320));
        assert!(guard.finish().is_empty());
        lock(&stream)
            .send(&encode_frame(
                7,
                &ClientMsg::Reply {
                    answer: ralph_server::chat::serve_proto::AskReply::Line(Some("y".into())),
                },
            ))
            .unwrap();
        assert_eq!(handle.join().unwrap(), (Some("y".into()), false));
    }

    #[test]
    fn reconnect_replays_missed_inbox_and_alert_pushes_once() {
        let serve_id = ServeId::new(2, 55);
        let (client, mut server) = UnixStream::pair().unwrap();
        client
            .set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        let report = ralph_core::worker::Report::from_worker(
            &WorkerId::parse("w1").unwrap(),
            chrono::DateTime::UNIX_EPOCH,
            ralph_core::worker::ReportStatus::Done,
            "finished".into(),
        );
        let p2 = push_inbox_event(&ralph_core::chat_process::SessionKey::Main, report, 1);
        let p3 = PushEvent::Alert {
            thread: None,
            notice: "w2 blocked".into(),
        };
        let p4 = PushEvent::Alert {
            thread: None,
            notice: "live during replay".into(),
        };
        let server_thread = thread::spawn(move || {
            let mut line = String::new();
            BufReader::new(&server).read_line(&mut line).unwrap();
            let frame = decode_frame::<ClientMsg>(line.trim_end()).unwrap();
            assert_eq!(
                frame.body,
                ClientMsg::Replay {
                    serve_id,
                    after: EventSeq(1)
                }
            );
            for (id, msg) in [
                (
                    0,
                    ServerMsg::Push {
                        seq: EventSeq(3),
                        event: p3.clone(),
                    },
                ),
                (
                    frame.id,
                    ServerMsg::Push {
                        seq: EventSeq(2),
                        event: p2,
                    },
                ),
                (
                    frame.id,
                    ServerMsg::Push {
                        seq: EventSeq(3),
                        event: p3,
                    },
                ),
                (
                    0,
                    ServerMsg::Push {
                        seq: EventSeq(4),
                        event: p4,
                    },
                ),
                (
                    frame.id,
                    ServerMsg::ReplayEnd {
                        head_seq: EventSeq(3),
                        outcome: ReplayOutcome::Truncated,
                    },
                ),
            ] {
                server.write_all(encode_frame(id, &msg).as_bytes()).unwrap();
            }
        });

        let mut wire = Wire::new(client);
        wire.liveness = fast_liveness();
        wire.serve_id = Some(serve_id);
        let got = replay_after_hello(&mut wire, Some((serve_id, EventSeq(1))), 9, &|| false)
            .unwrap()
            .unwrap();
        server_thread.join().unwrap();
        let lines: Vec<String> = got.iter().filter_map(read_push).map(|p| p.line).collect();
        assert_eq!(
            lines,
            vec![
                "main/w1 done (1 unread): finished",
                "w2 blocked",
                TRUNCATED_NOTICE,
                "live during replay",
            ]
        );
        assert_eq!(wire.last_seq, EventSeq(4));

        let (c2, _s2) = UnixStream::pair().unwrap();
        let mut next = Wire::new(c2);
        next.serve_id = Some(ServeId::new(3, 99));
        next.last_seq = EventSeq::ZERO;
        let skipped = replay_after_hello(&mut next, Some((serve_id, wire.last_seq)), 10, &|| false)
            .unwrap()
            .unwrap();
        assert!(skipped.is_empty());
        wire.replace(next);
        assert_eq!(wire.last_seq, EventSeq::ZERO);
        assert_eq!(wire.serve_id, Some(ServeId::new(3, 99)));
    }
}
