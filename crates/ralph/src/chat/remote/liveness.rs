use super::idle::{lock, Wire};
use super::{
    across_attempts, dial, greet, wait_step, Dialed, Loss, Reconnected, RemoteSession, WaitStep,
};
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
    dial(&remote.socket, |stop| {
        let Some(mut wire) = greet(&remote.socket, stop)? else {
            return Ok(None);
        };
        wire.liveness = liveness;
        let Some(mut replayed) = replay_after_hello(&mut wire, prev, 2, stop)? else {
            return Ok(None);
        };
        lock(&remote.stream).replace(wire);
        let Some(reattach) = remote.reattach(stop)? else {
            return Ok(None);
        };
        let reattach = across_attempts(&mut fell_back, reattach);
        Ok(remote.missed(stop)?.map(|missed| {
            replayed.extend(missed);
            (reattach, replayed)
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
    pub(super) fn start(stream: Arc<Mutex<Wire>>) -> Self {
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let signal = Arc::clone(&stop);
        let handle = thread::spawn(move || keepalive_loop(stream, signal));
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

fn keepalive_loop(stream: Arc<Mutex<Wire>>, stop: Arc<(Mutex<bool>, Condvar)>) -> Vec<ServerMsg> {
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
                Ok(Some(msg)) => buffered.push(msg),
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
