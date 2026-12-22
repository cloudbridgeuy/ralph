use super::ask::Wire;
use super::clients::{write_frame, Writer};
use super::Host;
use ralph_core::chat_socket::MAX_FRAME_BYTES;
use ralph_core::serve_event_log::{EventSeq, ReplayOutcome, ServeId};
use ralph_server::chat::claim::fresh_serve_id;
use ralph_server::chat::serve_proto::{decode_frame, ClientMsg, Envelope, ServerMsg};
use ralph_server::warn::warn_if_err;
use std::io::{self, BufRead, Read};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub(super) struct BootIdentity {
    generation: AtomicU64,
    nonce: u64,
}

impl BootIdentity {
    pub(super) fn fresh() -> Result<Self, String> {
        let id = fresh_serve_id(0).map_err(|error| error.to_string())?;
        Ok(Self {
            generation: AtomicU64::new(id.generation),
            nonce: id.nonce,
        })
    }

    #[cfg(test)]
    pub(super) fn fallback() -> Self {
        Self::fresh().unwrap_or(Self {
            generation: AtomicU64::new(0),
            nonce: 1,
        })
    }

    pub(super) fn set_generation(&self, generation: u64) {
        self.generation.store(generation, Ordering::SeqCst);
    }

    pub(super) fn serve_id(&self) -> ServeId {
        ServeId::new(self.generation.load(Ordering::SeqCst), self.nonce)
    }
}

pub(super) fn greet_reply(
    host: &Host,
    writer: &Writer,
    id: u64,
    reply: &ServerMsg,
    number: u64,
) -> io::Result<u64> {
    host.clients.greet_number(writer, id, number, |head_seq| {
        let mut msg = reply.clone();
        if let ServerMsg::Hello { head_seq: seq, .. } = &mut msg {
            *seq = head_seq;
        }
        msg
    })
}

pub(super) fn handle_replay(
    host: &Host,
    writer: &Writer,
    id: u64,
    serve_id: ServeId,
    after: EventSeq,
) -> io::Result<ServerMsg> {
    if serve_id != host.serve_id() {
        return Ok(ServerMsg::ReplayEnd {
            head_seq: host.clients.head_seq(),
            outcome: ReplayOutcome::Truncated,
        });
    }
    let slice = host.clients.replay_since(after);
    for (seq, event) in slice.events {
        write_frame(writer, id, &ServerMsg::Push { seq, event })?;
    }
    Ok(ServerMsg::ReplayEnd {
        head_seq: slice.head,
        outcome: slice.outcome,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Contact {
    Up,
    Gone,
    Ended,
}

pub(super) struct HoldProbe {
    pending: Vec<u8>,
    last_rx: Instant,
    timeout: Duration,
    observed: Option<(super::ServeLog, u64)>,
}

impl HoldProbe {
    pub(super) fn new(timeout: Duration) -> Self {
        Self {
            pending: Vec::new(),
            last_rx: Instant::now(),
            timeout,
            observed: None,
        }
    }

    pub(super) fn check(&mut self, wire: &mut Wire<'_>) -> Contact {
        if wire.reader.stream().set_nonblocking(true).is_err() {
            return Contact::Gone;
        }
        self.observed = wire.reader.trace();
        let contact = self.drain(wire);
        warn_if_err(
            wire.reader.stream().set_nonblocking(false),
            "Failed to restore hold socket blocking mode",
        );
        match contact {
            Contact::Up if self.last_rx.elapsed() >= self.timeout => Contact::Gone,
            contact => contact,
        }
    }

    fn drain(&mut self, wire: &mut Wire<'_>) -> Contact {
        loop {
            if self.pending.len() > MAX_FRAME_BYTES {
                return Contact::Ended;
            }
            let room = (MAX_FRAME_BYTES + 1 - self.pending.len()) as u64;
            match (&mut *wire.reader)
                .take(room)
                .read_until(b'\n', &mut self.pending)
            {
                Ok(0) => return Contact::Gone,
                Ok(_) if self.pending.ends_with(b"\n") => {
                    self.last_rx = Instant::now();
                    let line = std::mem::take(&mut self.pending);
                    let text = String::from_utf8_lossy(&line);
                    let decoded = decode_frame::<ClientMsg>(text.trim_end());
                    super::log::observe_frame(self.observed, &decoded);
                    let Ok(Envelope {
                        id,
                        body: ClientMsg::Ping { token },
                        ..
                    }) = decoded
                    else {
                        return Contact::Ended;
                    };
                    if write_frame(wire.writer, id, &ServerMsg::Pong { token }).is_err() {
                        return Contact::Gone;
                    }
                }
                Ok(_) => self.last_rx = Instant::now(),
                Err(e) if is_would_block(e.kind()) => return Contact::Up,
                Err(_) => return Contact::Gone,
            }
        }
    }
}

fn is_would_block(kind: io::ErrorKind) -> bool {
    matches!(
        kind,
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
    )
}

#[cfg(test)]
pub(crate) fn run_wire_ask_for_test(
    server: std::os::unix::net::UnixStream,
    timeout: Duration,
) -> (Option<String>, bool) {
    use super::ask::{SharedWriter, WireAsk};
    use super::clients::client_writer;
    use ralph_core::cancel::CancelToken;
    use ralph_server::chat::ask::Ask;

    let mut reader = io::BufReader::new(ralph_server::chat::serve_stream::ServeStream::from(
        server.try_clone().unwrap(),
    ));
    let writer = client_writer(server);
    let mut ask = WireAsk::with_timeout(
        &mut reader,
        SharedWriter(writer),
        7,
        CancelToken::default(),
        timeout,
    );
    (ask.answer("Edit? "), ask.lost())
}

#[cfg(test)]
mod tests {
    use super::super::ask::{SharedWriter, WireAsk};
    use super::super::clients::client_writer;
    use super::super::connection::slot;
    use super::*;
    use ralph_core::cancel::CancelToken;
    use ralph_core::chat_process::SessionKey;
    use ralph_core::serve_event_log::PingToken;
    use ralph_core::serve_supervisor::{Effect, Input, Supervisor};
    use ralph_server::chat::ask::Ask;
    use ralph_server::chat::serve_proto::{encode_frame, PushEvent};
    use ralph_server::chat::serve_stream::ServeStream;
    use std::io::{BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::sync::{mpsc, Arc, Mutex};
    use std::thread;

    fn test_host() -> (tempfile::TempDir, Arc<Host>) {
        let dir = tempfile::tempdir().unwrap();
        let (supervisor, _) = Supervisor::start();
        let host = Arc::new(Host::over(dir.path().to_path_buf(), supervisor));
        (dir, host)
    }

    #[test]
    fn dead_tunnel_during_wire_ask_releases_busy_slot() {
        let (_dir, host) = test_host();
        let (server, client) = UnixStream::pair().unwrap();
        server
            .set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let (reader, writer) = (
            BufReader::new(ServeStream::from(server.try_clone().unwrap())),
            client_writer(server),
        );
        let cancel = CancelToken::default();
        let (ask_cancel, host_clone) = (cancel.clone(), Arc::clone(&host));
        let (done_tx, done_rx) = mpsc::channel();
        let handle = thread::spawn(move || {
            let mut reader = reader;
            let (reply, _) = slot(&host_clone, &SessionKey::Main, |_| {
                let mut ask = WireAsk::with_timeout(
                    &mut reader,
                    SharedWriter(writer),
                    7,
                    ask_cancel,
                    Duration::from_millis(150),
                );
                assert_eq!(ask.answer("Proceed? "), None);
                assert!(ask.lost());
                Ok(ServerMsg::TurnDone)
            });
            let _ = done_tx.send(reply);
        });
        let mut line = String::new();
        BufReader::new(client).read_line(&mut line).unwrap();
        assert!(matches!(
            decode_frame::<ServerMsg>(line.trim_end()).unwrap().body,
            ServerMsg::Ask { .. }
        ));
        let released = done_rx.recv_timeout(Duration::from_millis(500));
        cancel.cancel();
        handle.join().unwrap();
        assert!(released.is_ok(), "dead tunnel must release busy slot");
        assert!(host
            .supervisor
            .lock()
            .unwrap()
            .step(Input::Send(SessionKey::Main))
            .contains(&Effect::Run(SessionKey::Main)));
    }

    #[test]
    fn hold_probe_answers_ping_and_expires_on_silence() {
        let (server, mut client) = UnixStream::pair().unwrap();
        let (mut reader, writer) = (
            BufReader::new(ServeStream::from(server.try_clone().unwrap())),
            client_writer(server),
        );
        let mut wire = Wire {
            id: 5,
            reader: &mut reader,
            writer: &writer,
            timeout: Duration::from_millis(120),
        };
        let mut probe = HoldProbe::new(Duration::from_millis(120));
        client
            .write_all(
                encode_frame(
                    99,
                    &ClientMsg::Ping {
                        token: PingToken(7),
                    },
                )
                .as_bytes(),
            )
            .unwrap();
        assert_eq!(probe.check(&mut wire), Contact::Up);
        let mut line = String::new();
        BufReader::new(&client).read_line(&mut line).unwrap();
        let pong = decode_frame::<ServerMsg>(line.trim_end()).unwrap();
        assert_eq!(pong.id, 99);
        assert!(matches!(pong.body, ServerMsg::Pong { token } if token == PingToken(7)));
        thread::sleep(Duration::from_millis(130));
        assert_eq!(probe.check(&mut wire), Contact::Gone);
    }

    #[test]
    fn hold_probe_tells_a_lost_client_from_one_that_ends_the_hold() {
        let (server, mut client) = UnixStream::pair().unwrap();
        let (mut reader, writer) = (
            BufReader::new(ServeStream::from(server.try_clone().unwrap())),
            client_writer(server),
        );
        let timeout = Duration::from_secs(15);
        let mut wire = Wire {
            id: 5,
            reader: &mut reader,
            writer: &writer,
            timeout,
        };
        let mut probe = HoldProbe::new(timeout);
        let cancel = encode_frame(5, &ClientMsg::Cancel { thread: None });
        client.write_all(cancel.as_bytes()).unwrap();
        assert_eq!(probe.check(&mut wire), Contact::Ended);
        client.shutdown(std::net::Shutdown::Both).unwrap();
        assert_eq!(probe.check(&mut wire), Contact::Gone);
    }

    #[test]
    fn replay_uses_request_id_and_truncates_on_wrong_serve_id() {
        let (_dir, host) = test_host();
        for n in ["one", "two"] {
            host.clients.push_event(PushEvent::Alert {
                thread: None,
                notice: n.into(),
            });
        }
        let buf = Arc::new(Mutex::new(Vec::<u8>::new()));
        let writer: Writer = buf.clone();
        assert!(matches!(
            handle_replay(&host, &writer, 11, host.serve_id(), EventSeq(1)).unwrap(),
            ServerMsg::ReplayEnd {
                head_seq: EventSeq(2),
                outcome: ReplayOutcome::Complete
            }
        ));
        let raw = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
        let frames: Vec<_> = raw
            .lines()
            .map(|l| decode_frame::<ServerMsg>(l).unwrap())
            .collect();
        assert_eq!((frames.len(), frames[0].id), (1, 11));
        assert!(matches!(
            frames[0].body,
            ServerMsg::Push {
                seq: EventSeq(2),
                ..
            }
        ));
        assert!(matches!(
            handle_replay(&host, &writer, 12, ServeId::new(99, 99), EventSeq::ZERO).unwrap(),
            ServerMsg::ReplayEnd {
                head_seq: EventSeq(2),
                outcome: ReplayOutcome::Truncated
            }
        ));
    }
}
