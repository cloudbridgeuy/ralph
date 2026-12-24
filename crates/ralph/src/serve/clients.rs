use super::ServeLog;
use ralph_core::chat_pair::{
    facts, leader, no_prompt_pane, refusal, PairFacts, PairId, PairRole, PairSeat,
};
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_thread::ThreadId;
use ralph_core::serve_event_log::{EventLog, EventSeq, ReplaySlice};
use ralph_core::serve_log::{Arrival, FirstCut, PaneHistory, WRITE_TIMEOUT};
use ralph_server::chat::serve_proto::{
    encode_frame, PushEvent, ServerMsg, Shows, SteerRefused, WireScreen,
};
use ralph_server::chat::serve_stream::ServeStream;
use ralph_server::warn::warn_if_err;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::net::Shutdown;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) const NOT_ATTACHED: &str = "this connection is not attached";

pub(super) type Writer = Arc<Mutex<dyn Write + Send>>;

#[cfg(test)]
pub(super) fn client_writer(stream: impl Into<ServeStream>) -> Writer {
    Arc::new(Mutex::new(Outlet::Open(stream.into())))
}

pub(super) struct LoggedOutlet {
    outlet: Outlet<ServeStream>,
    clients: std::sync::Weak<Clients>,
    log: ServeLog,
    number: u64,
    cut: Option<FirstCut>,
}

impl LoggedOutlet {
    pub(super) fn new(
        stream: ServeStream,
        clients: &Arc<Clients>,
        log: ServeLog,
        number: u64,
    ) -> Self {
        Self {
            outlet: Outlet::Open(stream),
            clients: Arc::downgrade(clients),
            log,
            number,
            cut: Some(FirstCut::default()),
        }
    }

    pub(super) fn finish(&mut self) -> Option<io::ErrorKind> {
        self.cut.take()?.reason()
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct ReportedCut(io::Error);

pub(super) fn reported(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|cause| cause.is::<ReportedCut>())
}

impl Write for LoggedOutlet {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_all(buf).map(|()| buf.len())
    }

    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        let Some(cut) = self.cut.as_mut() else {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                ReportedCut(io::ErrorKind::BrokenPipe.into()),
            ));
        };
        self.outlet.write_all(buf).map_err(|error| {
            if cut.reason().is_none() {
                let seat = self
                    .clients
                    .upgrade()
                    .and_then(|clients| clients.log_seat(self.number));
                if let Some(event) = cut.record(error.kind(), seat) {
                    self.log.client(self.number, event);
                }
            }
            io::Error::new(error.kind(), ReportedCut(error))
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        self.outlet.flush()
    }
}

trait SendSide {
    fn limit_write(&self, left: Duration) -> io::Result<()>;
    fn close_write(&self) -> io::Result<()>;
}

impl SendSide for ServeStream {
    fn limit_write(&self, left: Duration) -> io::Result<()> {
        self.set_write_timeout(Some(left))
            .or_else(|error| match error.kind() {
                io::ErrorKind::InvalidInput => Ok(()),
                _ => Err(error),
            })
    }

    fn close_write(&self) -> io::Result<()> {
        self.shutdown(Shutdown::Write)
            .or_else(|error| match error.kind() {
                io::ErrorKind::NotConnected => Ok(()),
                _ => Err(error),
            })
    }
}

struct Deadline<'a, S> {
    sink: &'a mut S,
    end: Instant,
}

impl<S: Write + SendSide> Write for Deadline<'_, S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let left = self.end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.sink.limit_write(left)?;
        self.sink.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.sink.flush()
    }
}

enum Outlet<S> {
    Open(S),
    Cut,
}

impl<S: Write + SendSide> Outlet<S> {
    fn open(&mut self) -> io::Result<&mut S> {
        match self {
            Self::Open(sink) => Ok(sink),
            Self::Cut => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }
}

impl<S: Write + SendSide> Write for Outlet<S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.open()?.write(buf)
    }

    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        let sink = self.open()?;
        let end = Instant::now() + WRITE_TIMEOUT;
        let written = Deadline { sink, end }.write_all(buf);
        if written.is_err() {
            warn_if_err(
                sink.close_write(),
                "Failed to close the stream of a stuck client",
            );
            *self = Self::Cut;
        }
        written
    }

    fn flush(&mut self) -> io::Result<()> {
        self.open()?.flush()
    }
}

pub(super) fn write_frame(writer: &Writer, id: u64, msg: &ServerMsg) -> std::io::Result<()> {
    writer
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .write_all(encode_frame(id, msg).as_bytes())
}

#[derive(Clone)]
struct Client {
    id: u64,
    writer: Writer,
    session: SessionKey,
    seat: Option<PairSeat>,
    displaced: Option<PairSeat>,
    pane: Option<u64>,
    feed: Feed,
}

#[derive(Clone, Default)]
enum Feed {
    #[default]
    Off,
    On(Vec<WireScreen>),
}

#[derive(Default)]
pub(super) struct Clients {
    attached: Mutex<Vec<Client>>,
    questions: Mutex<BTreeMap<PairId, WireScreen>>,
    log: Mutex<EventLog<PushEvent>>,
    push_order: Mutex<()>,
    next: AtomicU64,
    panes: Mutex<PaneHistory>,
}

impl Clients {
    fn attached(&self) -> std::sync::MutexGuard<'_, Vec<Client>> {
        self.attached
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn log(&self) -> std::sync::MutexGuard<'_, EventLog<PushEvent>> {
        self.log
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(super) fn head_seq(&self) -> EventSeq {
        self.log().head()
    }

    pub(super) fn replay_since(&self, after: EventSeq) -> ReplaySlice<PushEvent> {
        self.log().since(after)
    }

    #[cfg(test)]
    pub(super) fn greet(
        &self,
        writer: &Writer,
        id: u64,
        hello: &ServerMsg,
    ) -> std::io::Result<u64> {
        self.greet_hello(writer, id, |_| hello.clone())
    }

    pub(super) fn allocate(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed) + 1
    }

    #[cfg(test)]
    pub(super) fn greet_hello(
        &self,
        writer: &Writer,
        id: u64,
        make_hello: impl FnOnce(EventSeq) -> ServerMsg,
    ) -> std::io::Result<u64> {
        let client = self.allocate();
        self.greet_number(writer, id, client, make_hello)
    }

    pub(super) fn greet_number(
        &self,
        writer: &Writer,
        id: u64,
        client: u64,
        make_hello: impl FnOnce(EventSeq) -> ServerMsg,
    ) -> std::io::Result<u64> {
        let mut stream = writer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let head_seq = self.head_seq();
        let hello = make_hello(head_seq);
        self.attached().push(Client {
            id: client,
            writer: Arc::clone(writer),
            session: SessionKey::Main,
            seat: None,
            displaced: None,
            pane: None,
            feed: Feed::Off,
        });
        if let Err(error) = stream.write_all(encode_frame(id, &hello).as_bytes()) {
            drop(stream);
            self.detach(client);
            return Err(error);
        }
        Ok(client)
    }

    fn questions(&self) -> std::sync::MutexGuard<'_, BTreeMap<PairId, WireScreen>> {
        self.questions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(super) fn detach(&self, client: u64) {
        let asker = self
            .seat(client)
            .filter(|seat| seat.role == PairRole::Prompt);
        self.attached().retain(|peer| peer.id != client);
        if let Some(seat) = asker {
            self.questions().remove(&seat.id);
        }
    }

    pub(super) fn claim_pair(&self, client: u64, seat: PairSeat) -> Result<String, String> {
        let mut attached = self.attached();
        let taken = attached
            .iter()
            .filter(|peer| peer.id != client)
            .filter_map(|peer| peer.seat.as_ref());
        if let Some(message) = refusal(taken, &seat) {
            return Err(message);
        }
        let peer = attached
            .iter_mut()
            .find(|peer| peer.id == client)
            .ok_or(NOT_ATTACHED)?;
        let message = format!("pair {} claimed", seat.id);
        peer.seat = Some(seat);
        Ok(message)
    }

    pub(super) fn pane_arrival(&self, pane: u64) -> Arrival {
        self.panes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .claim(pane)
    }

    pub(super) fn claim_pane(
        &self,
        client: u64,
        seat: PairSeat,
        pane: u64,
    ) -> Result<String, String> {
        for peer in self.attached().iter_mut() {
            if peer.id == client {
                peer.pane = Some(pane);
            } else if peer.pane == Some(pane) && peer.seat.is_some() {
                peer.displaced = peer.seat.take();
            }
        }
        self.claim_pair(client, seat)
    }

    pub(super) fn start_feed(&self, client: u64) {
        let pair = self.seat(client).map(|seat| seat.id);
        let waiting = pair.and_then(|pair| self.questions().get(&pair).cloned());
        self.set_feed(client, Feed::On(waiting.into_iter().collect()));
    }

    pub(super) fn stop_feed(&self, client: u64) {
        self.set_feed(client, Feed::Off);
    }

    fn set_feed(&self, client: u64, feed: Feed) {
        if let Some(peer) = self.attached().iter_mut().find(|peer| peer.id == client) {
            peer.feed = feed;
        }
    }

    pub(super) fn take_feed(&self, client: u64) -> Vec<WireScreen> {
        let mut attached = self.attached();
        match attached.iter_mut().find(|peer| peer.id == client) {
            Some(Client {
                feed: Feed::On(queued),
                ..
            }) => std::mem::take(queued),
            _ => Vec::new(),
        }
    }

    pub(super) fn show(&self, pair: &PairId, screen: &WireScreen, shows: Shows) -> usize {
        match shows {
            Shows::Question => {
                self.questions().insert(pair.clone(), screen.clone());
            }
            Shows::Answer => {
                self.questions().remove(pair);
            }
            Shows::Result => {}
        }
        let output = PairSeat {
            id: pair.clone(),
            role: PairRole::Output,
        };
        let mut outputs = 0;
        for peer in self.attached().iter_mut() {
            if let (Some(seat), Feed::On(queued)) = (&peer.seat, &mut peer.feed) {
                if *seat == output {
                    queued.push(screen.clone());
                    outputs += 1;
                }
            }
        }
        outputs
    }

    pub(super) fn log_seat(&self, client: u64) -> Option<PairSeat> {
        let attached = self.attached();
        let peer = attached.iter().find(|peer| peer.id == client)?;
        peer.seat.as_ref().or(peer.displaced.as_ref()).cloned()
    }

    pub(super) fn seat(&self, client: u64) -> Option<PairSeat> {
        let attached = self.attached();
        attached.iter().find(|peer| peer.id == client)?.seat.clone()
    }

    pub(super) fn prompts(&self) -> Vec<PairId> {
        let mut prompts: Vec<PairId> = self
            .attached()
            .iter()
            .filter_map(|peer| peer.seat.as_ref())
            .filter(|seat| seat.role == PairRole::Prompt)
            .map(|seat| seat.id.clone())
            .collect();
        prompts.sort();
        prompts
    }

    pub(super) fn prompt_panes(&self) -> Vec<(Writer, SessionKey, Option<PairFacts>)> {
        let attached = self.attached();
        let seats = || attached.iter().filter_map(|peer| peer.seat.as_ref());
        attached
            .iter()
            .filter_map(|peer| {
                let seat = peer
                    .seat
                    .as_ref()
                    .filter(|seat| seat.role == PairRole::Prompt)?;
                let writer = Arc::clone(&peer.writer);
                Some((writer, peer.session.clone(), facts(seats(), seat)))
            })
            .collect()
    }

    pub(super) fn pair_facts(&self, client: u64) -> Option<PairFacts> {
        let attached = self.attached();
        let own = attached.iter().find(|peer| peer.id == client)?;
        facts(
            attached.iter().filter_map(|peer| peer.seat.as_ref()),
            own.seat.as_ref()?,
        )
    }

    pub(super) fn leader_session(&self, client: u64) -> Result<SessionKey, String> {
        let attached = self.attached();
        let own = attached
            .iter()
            .find(|peer| peer.id == client)
            .and_then(|peer| peer.seat.as_ref())
            .ok_or("follow needs a pair claim with the output role")?;
        let seats = attached
            .iter()
            .filter_map(|peer| Some((peer.seat.as_ref()?, &peer.session)));
        leader(seats, own)
            .cloned()
            .ok_or_else(|| no_prompt_pane(&own.id))
    }

    pub(super) fn set_session(&self, client: u64, session: SessionKey) {
        if let Some(peer) = self.attached().iter_mut().find(|peer| peer.id == client) {
            peer.session = session;
        }
    }

    pub(super) fn steer(&self, pair: &PairId, session: SessionKey) -> Result<(), SteerRefused> {
        let mut attached = self.attached();
        let prompt = attached.iter_mut().find(|peer| {
            peer.seat
                .as_ref()
                .is_some_and(|seat| seat.id == *pair && seat.role == PairRole::Prompt)
        });
        let peer = prompt.ok_or_else(|| SteerRefused::NoPrompt { pair: pair.clone() })?;
        peer.session = session;
        Ok(())
    }

    pub(super) fn clear_session(&self, session: &SessionKey) {
        for peer in self.attached().iter_mut() {
            if peer.session == *session {
                peer.session = SessionKey::Main;
            }
        }
    }

    pub(super) fn attached_threads(&self) -> BTreeSet<ThreadId> {
        self.attached()
            .iter()
            .filter_map(|peer| match &peer.session {
                SessionKey::Thread(id) => Some(id.clone()),
                SessionKey::Main => None,
            })
            .collect()
    }

    pub(super) fn push_event(&self, event: PushEvent) -> EventSeq {
        let _order = self
            .push_order
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (seq, frame) = {
            let mut log = self.log();
            let next_seq = log.head().next();
            let frame = encode_frame(
                0,
                &ServerMsg::Push {
                    seq: next_seq,
                    event: event.clone(),
                },
            );
            let seq = log.push(frame.len(), event);
            (seq, frame)
        };
        self.broadcast_encoded(&frame);
        seq
    }

    pub(super) fn heartbeat(&self) {
        let seq = self.head_seq();
        let frame = encode_frame(0, &ServerMsg::Heartbeat { seq });
        self.broadcast_encoded(&frame);
    }

    fn broadcast_encoded(&self, frame: &str) {
        let recipients = self.attached().clone();
        for peer in recipients {
            let failed = {
                let mut stream = peer
                    .writer
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                stream.write_all(frame.as_bytes()).is_err()
            };
            if failed {
                self.detach(peer.id);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn push(&self, msg: &ServerMsg) {
        let frame = encode_frame(0, msg);
        self.broadcast_encoded(&frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_pair::{PairId, PairRole};
    use ralph_core::chat_process::SessionKey;
    use ralph_core::worker::Report;
    use ralph_server::chat::serve_proto::{decode_frame, hello_reply, push_inbox_event, VERSION};
    use std::cell::Cell;
    use std::collections::VecDeque;
    use std::io::{BufRead, BufReader, ErrorKind, Read};
    use std::os::unix::net::UnixStream;
    use std::rc::Rc;

    const GIVE_UP: Duration = Duration::from_millis(20);

    fn deaf_pair() -> (Writer, UnixStream, UnixStream) {
        let (server, peer) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(GIVE_UP)).unwrap();
        let reader = server.try_clone().unwrap();
        (client_writer(server), reader, peer)
    }

    fn notice(text: &str) -> ServerMsg {
        ServerMsg::Notice { text: text.into() }
    }

    fn oversized() -> ServerMsg {
        notice(&"x".repeat(1 << 20))
    }

    fn drain(peer: &mut UnixStream) -> Result<(), ErrorKind> {
        peer.read_to_end(&mut Vec::new())
            .map(drop)
            .map_err(|error| error.kind())
    }

    #[test]
    fn a_shown_screen_reaches_only_the_following_output_panes_of_its_pair() {
        let clients = Clients::default();
        let sink: Writer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let hello = hello_reply(VERSION);
        let pair = PairId::parse("calm-otter").unwrap();
        let seat = |id: &PairId, role| PairSeat {
            id: id.clone(),
            role,
        };
        let ids: Vec<u64> = (0..4)
            .map(|_| clients.greet(&sink, 1, &hello).unwrap())
            .collect();
        let other = PairId::parse("other-pair").unwrap();
        clients
            .claim_pair(ids[0], seat(&pair, PairRole::Prompt))
            .unwrap();
        clients
            .claim_pair(ids[1], seat(&pair, PairRole::Output))
            .unwrap();
        clients
            .claim_pair(ids[2], seat(&pair, PairRole::Output))
            .unwrap();
        clients
            .claim_pair(ids[3], seat(&other, PairRole::Output))
            .unwrap();
        for id in &ids {
            clients.start_feed(*id);
        }
        clients.stop_feed(ids[2]);
        let screen = WireScreen {
            text: "No live workers.".into(),
            styled: "No live workers.".into(),
            title: None,
        };
        assert_eq!(clients.show(&pair, &screen, Shows::Result), 1);
        assert_eq!(clients.take_feed(ids[1]), std::slice::from_ref(&screen));
        assert!(clients.take_feed(ids[1]).is_empty());
        assert!(clients.take_feed(ids[2]).is_empty());
        assert!(clients.take_feed(ids[3]).is_empty());
        clients.stop_feed(ids[1]);
        assert_eq!(clients.show(&pair, &screen, Shows::Result), 0);
        clients.start_feed(ids[1]);
        assert!(clients.take_feed(ids[1]).is_empty());
    }

    #[test]
    fn a_waiting_question_reaches_an_output_pane_that_joins_until_it_is_answered() {
        let clients = Clients::default();
        let sink: Writer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let hello = hello_reply(VERSION);
        let pair = PairId::parse("calm-otter").unwrap();
        let seat = |role| PairSeat {
            id: pair.clone(),
            role,
        };
        let prompt = clients.greet(&sink, 1, &hello).unwrap();
        let output = clients.greet(&sink, 1, &hello).unwrap();
        clients.claim_pair(prompt, seat(PairRole::Prompt)).unwrap();
        clients.claim_pair(output, seat(PairRole::Output)).unwrap();
        let screen = |text: &str| WireScreen {
            text: text.into(),
            styled: text.into(),
            title: None,
        };
        assert_eq!(
            clients.show(&pair, &screen("merge? [y/n]"), Shows::Question),
            0
        );
        clients.start_feed(output);
        assert_eq!(clients.take_feed(output), [screen("merge? [y/n]")]);
        clients.start_feed(output);
        assert_eq!(clients.take_feed(output), [screen("merge? [y/n]")]);
        assert_eq!(
            clients.show(&pair, &screen("answered: n"), Shows::Answer),
            1
        );
        clients.start_feed(output);
        assert!(clients.take_feed(output).is_empty());
        clients.show(&pair, &screen("drop? [y/n]"), Shows::Question);
        clients.detach(prompt);
        clients.start_feed(output);
        assert!(clients.take_feed(output).is_empty());
    }

    #[test]
    fn a_client_whose_push_times_out_reads_eof() {
        let (writer, _reader, mut peer) = deaf_pair();
        let clients = Clients::default();
        clients.greet(&writer, 1, &hello_reply(VERSION)).unwrap();
        clients.push(&oversized());
        assert_eq!(drain(&mut peer), Ok(()));
    }

    #[test]
    fn nothing_is_written_after_a_torn_frame() {
        let (writer, _reader, mut peer) = deaf_pair();
        assert!(write_frame(&writer, 1, &oversized()).is_err());
        let _ = drain(&mut peer);
        let later = write_frame(&writer, 2, &notice("later"));
        assert_eq!(
            later.map_err(|error| error.kind()),
            Err(ErrorKind::BrokenPipe)
        );
    }

    #[test]
    fn other_clients_still_get_the_push() {
        let (deaf, _reader, _peer) = deaf_pair();
        let buffer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let other: Writer = buffer.clone();
        let clients = Clients::default();
        clients.greet(&deaf, 1, &hello_reply(VERSION)).unwrap();
        clients.greet(&other, 1, &hello_reply(VERSION)).unwrap();
        clients.push(&oversized());
        let received = buffer.lock().unwrap();
        assert!(received.ends_with(encode_frame(0, &oversized()).as_bytes()));
    }

    #[test]
    fn a_cut_client_can_still_send_its_answer() {
        let (writer, reader, mut peer) = deaf_pair();
        assert!(write_frame(&writer, 1, &oversized()).is_err());
        peer.write_all(b"answer\n").unwrap();
        let mut answer = String::new();
        BufReader::new(reader).read_line(&mut answer).unwrap();
        assert_eq!(answer, "answer\n");
    }

    struct Script {
        answers: VecDeque<io::Result<usize>>,
        writes: Rc<Cell<usize>>,
        closes: Rc<Cell<usize>>,
    }

    impl Write for Script {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.writes.set(self.writes.get() + 1);
            self.answers.pop_front().unwrap_or(Ok(buf.len()))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl SendSide for Script {
        fn limit_write(&self, _: Duration) -> io::Result<()> {
            Ok(())
        }

        fn close_write(&self) -> io::Result<()> {
            self.closes.set(self.closes.get() + 1);
            Ok(())
        }
    }

    fn scripted(first: ErrorKind) -> (Outlet<Script>, Rc<Cell<usize>>, Rc<Cell<usize>>) {
        let writes = Rc::new(Cell::new(0));
        let closes = Rc::new(Cell::new(0));
        let script = Script {
            answers: VecDeque::from([Err(first.into())]),
            writes: Rc::clone(&writes),
            closes: Rc::clone(&closes),
        };
        (Outlet::Open(script), writes, closes)
    }

    #[test]
    fn an_interrupted_write_does_not_cut_the_client() {
        let (mut outlet, writes, closes) = scripted(ErrorKind::Interrupted);
        assert!(outlet.write_all(b"frame").is_ok());
        assert_eq!((writes.get(), closes.get()), (2, 0));
    }

    #[test]
    fn a_failed_write_cuts_the_client_once() {
        let (mut outlet, writes, closes) = scripted(ErrorKind::WouldBlock);
        let kinds = [(); 2].map(|()| outlet.write_all(b"frame").map_err(|error| error.kind()));
        assert_eq!(
            kinds,
            [Err(ErrorKind::WouldBlock), Err(ErrorKind::BrokenPipe)]
        );
        assert_eq!((writes.get(), closes.get()), (1, 1));
    }

    #[test]
    fn a_large_frame_to_a_deaf_client_waits_one_deadline() {
        let (server, _peer) = UnixStream::pair().unwrap();
        server.set_write_timeout(Some(WRITE_TIMEOUT)).unwrap();
        let mut outlet = Outlet::Open(ServeStream::from(server));
        let frame = vec![b'x'; 8 << 20];
        let began = Instant::now();
        assert!(outlet.write_all(&frame).is_err());
        let waited = began.elapsed();
        let limit = WRITE_TIMEOUT + Duration::from_secs(1);
        assert!(waited < limit, "waited {waited:?}");
        assert!(matches!(outlet, Outlet::Cut));
    }

    #[test]
    fn every_greeted_client_receives_inbox_reports() {
        let clients = Clients::default();
        let buffers = [(); 2].map(|()| {
            let buffer = Arc::new(Mutex::new(Vec::<u8>::new()));
            let writer: Writer = buffer.clone();
            clients.greet(&writer, 1, &hello_reply(VERSION)).unwrap();
            buffer
        });
        let report = Report::from_worker(
            &ralph_core::worker::WorkerId::parse("w1").unwrap(),
            chrono::DateTime::UNIX_EPOCH,
            ralph_core::worker::ReportStatus::Done,
            "finished".into(),
        );
        clients.push_event(push_inbox_event(&SessionKey::Main, report, 1));
        for buffer in buffers {
            let bytes = buffer.lock().unwrap();
            let frames: Vec<_> = std::str::from_utf8(&bytes)
                .unwrap()
                .lines()
                .map(|line| decode_frame::<ServerMsg>(line).unwrap())
                .collect();
            assert_eq!(frames.len(), 2);
            assert_eq!(frames[0].id, 1);
            assert!(matches!(frames[0].body, ServerMsg::Hello { .. }));
            assert_eq!(frames[1].id, 0);
            assert!(matches!(
                frames[1].body,
                ServerMsg::Push {
                    seq: EventSeq(1),
                    event: PushEvent::Inbox {
                        thread: None,
                        unread: 1,
                        ..
                    }
                }
            ));
        }
    }

    #[test]
    fn clients_attached_threads_tracks_attach_close_and_detach() {
        let clients = Clients::default();
        let t1 = ThreadId::parse("t1").unwrap();
        let t2 = ThreadId::parse("t2").unwrap();
        let buf: Writer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let c1 = clients.greet(&buf, 1, &hello_reply(VERSION)).unwrap();
        assert!(clients.attached_threads().is_empty());
        clients.set_session(c1, SessionKey::Thread(t1.clone()));
        assert_eq!(clients.attached_threads(), BTreeSet::from([t1.clone()]));
        clients.set_session(c1, SessionKey::Thread(t2.clone()));
        assert_eq!(clients.attached_threads(), BTreeSet::from([t2.clone()]));
        clients.detach(c1);
        assert!(clients.attached_threads().is_empty());
    }

    fn seat(id: &str, role: PairRole) -> PairSeat {
        PairSeat {
            id: PairId::parse(id).unwrap(),
            role,
        }
    }

    #[test]
    fn a_pair_id_takes_one_prompt_pane_until_it_detaches() {
        let clients = Clients::default();
        let buf: Writer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let join = || clients.greet(&buf, 1, &hello_reply(VERSION)).unwrap();
        let (first, second) = (join(), join());
        let prompt = seat("calm-otter", PairRole::Prompt);
        assert_eq!(
            clients.claim_pair(first, prompt.clone()),
            Ok("pair calm-otter claimed".to_string())
        );
        assert!(clients.claim_pair(first, prompt.clone()).is_ok());
        let refused = clients.claim_pair(second, prompt.clone()).unwrap_err();
        assert!(refused.contains("pair calm-otter is already in use"));
        assert_eq!(clients.pair_facts(second), None);
        assert!(clients
            .claim_pair(second, seat("shy-wren", PairRole::Prompt))
            .is_ok());
        clients.detach(first);
        assert!(clients.claim_pair(second, prompt).is_ok());
        assert!(clients
            .claim_pair(first, seat("a", PairRole::Prompt))
            .is_err());
    }

    #[test]
    fn an_output_pane_finds_the_session_of_the_prompt_pane_on_its_id() {
        let clients = Clients::default();
        let buf: Writer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let join = || clients.greet(&buf, 1, &hello_reply(VERSION)).unwrap();
        let (pane, follower) = (join(), join());
        assert!(clients.leader_session(follower).is_err());
        clients
            .claim_pair(follower, seat("calm-otter", PairRole::Output))
            .unwrap();
        let alone = clients.leader_session(follower).unwrap_err();
        assert!(alone.starts_with("no prompt pane has pair calm-otter"));
        clients
            .claim_pair(pane, seat("calm-otter", PairRole::Prompt))
            .unwrap();
        assert_eq!(clients.leader_session(follower), Ok(SessionKey::Main));
        let side = SessionKey::Thread(ThreadId::parse("t1").unwrap());
        clients.set_session(pane, side.clone());
        assert_eq!(clients.leader_session(follower), Ok(side));
        assert!(clients.leader_session(pane).is_err());
        clients.detach(pane);
        assert!(clients.leader_session(follower).is_err());
    }

    #[test]
    fn a_prompt_pane_sees_how_many_output_panes_follow_its_id() {
        let clients = Clients::default();
        let buf: Writer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let join = || clients.greet(&buf, 1, &hello_reply(VERSION)).unwrap();
        let (pane, follower, stranger) = (join(), join(), join());
        let outputs = |client| clients.pair_facts(client).map(|facts| facts.outputs);
        assert_eq!(outputs(pane), None);
        clients
            .claim_pair(pane, seat("calm-otter", PairRole::Prompt))
            .unwrap();
        clients
            .claim_pair(stranger, seat("shy-wren", PairRole::Output))
            .unwrap();
        assert_eq!(outputs(pane), Some(0));
        clients
            .claim_pair(follower, seat("calm-otter", PairRole::Output))
            .unwrap();
        assert_eq!(outputs(pane), Some(1));
        assert_eq!(outputs(follower), None);
        clients.detach(follower);
        assert_eq!(outputs(pane), Some(0));
    }

    #[test]
    fn closing_a_thread_clears_every_attached_client() {
        let clients = Clients::default();
        let t1 = ThreadId::parse("t1").unwrap();
        let t2 = ThreadId::parse("t2").unwrap();
        let buf: Writer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let c1 = clients.greet(&buf, 1, &hello_reply(VERSION)).unwrap();
        let c2 = clients.greet(&buf, 1, &hello_reply(VERSION)).unwrap();
        let c3 = clients.greet(&buf, 1, &hello_reply(VERSION)).unwrap();
        clients.set_session(c1, SessionKey::Thread(t1.clone()));
        clients.set_session(c2, SessionKey::Thread(t1.clone()));
        clients.set_session(c3, SessionKey::Thread(t2.clone()));
        assert_eq!(
            clients.attached_threads(),
            BTreeSet::from([t1.clone(), t2.clone()])
        );
        clients.clear_session(&SessionKey::Thread(t1));
        assert_eq!(clients.attached_threads(), BTreeSet::from([t2]));
    }

    fn steer_pair() -> (Clients, PairId, u64, u64) {
        let clients = Clients::default();
        let sink: Writer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let hello = hello_reply(VERSION);
        let pair = PairId::parse("calm-otter").unwrap();
        let prompt = clients.greet(&sink, 1, &hello).unwrap();
        let output = clients.greet(&sink, 1, &hello).unwrap();
        let seat = |role| PairSeat {
            id: pair.clone(),
            role,
        };
        clients.claim_pair(output, seat(PairRole::Output)).unwrap();
        (clients, pair, prompt, output)
    }

    fn side() -> SessionKey {
        SessionKey::Thread(ThreadId::parse("side").unwrap())
    }

    #[test]
    fn a_steer_moves_the_prompt_seat_and_the_leader_session() {
        let (clients, pair, prompt, output) = steer_pair();
        let seat = PairSeat {
            id: pair.clone(),
            role: PairRole::Prompt,
        };
        clients.claim_pair(prompt, seat).unwrap();
        assert_eq!(clients.leader_session(output), Ok(SessionKey::Main));
        assert_eq!(clients.steer(&pair, side()), Ok(()));
        assert_eq!(clients.leader_session(output), Ok(side()));
    }

    #[test]
    fn a_steer_for_a_pair_without_a_prompt_is_refused() {
        let (clients, pair, _, output) = steer_pair();
        assert_eq!(
            clients.steer(&pair, side()),
            Err(SteerRefused::NoPrompt { pair: pair.clone() })
        );
        assert!(clients.leader_session(output).is_err());
    }
}
