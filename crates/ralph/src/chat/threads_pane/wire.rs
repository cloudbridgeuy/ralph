use chrono::{DateTime, Local};
use ralph_core::chat_socket::MAX_FRAME_BYTES;
use ralph_core::chat_status::Status;
use ralph_core::chat_thread_id::{RowState as ThreadRowState, ThreadId, ThreadRef};
use ralph_core::sanitize::strip_controls;
use ralph_core::serve_access::ConnectTarget;
use ralph_core::serve_event_log::{EventSeq, LivenessConfig, ServeId};
use ralph_core::serve_remote::{version_mismatch_client, FrameError};
use ralph_core::serve_supervisor::SHUTTING_DOWN;
use ralph_core::threads_pane::{status_with_report, AskNeed, BlockNeed, BoardPlace, Event};
use ralph_core::worker::{Report, ReportKind, Sender};
use ralph_server::chat::serve_proto::{
    decode_frame, encode_frame, ClientMsg, PushEvent, ServerMsg, Standing, WireReport, BAR_ID,
    VERSION,
};
use ralph_server::chat::serve_stream::ServeStream;
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender as Tx};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const READ_TIMEOUT: Duration = Duration::from_millis(50);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const FIRST_DELAY: Duration = Duration::from_millis(250);
const MAX_DELAY: Duration = Duration::from_secs(5);
const SLEEP_SLICE: Duration = Duration::from_millis(50);

pub(super) enum WireCmd {
    PollNow,
}

pub(super) struct WireHandle {
    pub(super) events: Receiver<Event>,
    pub(super) cmd: Tx<WireCmd>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for WireHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

const POLL_INTERVAL: Duration = Duration::from_secs(1);

pub(super) fn spawn(target: ConnectTarget, liveness: LivenessConfig) -> WireHandle {
    spawn_with_poll(target, liveness, POLL_INTERVAL)
}

pub(super) fn spawn_with_poll(
    target: ConnectTarget,
    liveness: LivenessConfig,
    poll: Duration,
) -> WireHandle {
    let (events_tx, events) = mpsc::channel();
    let (cmd, cmd_rx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let thread = thread::spawn(move || {
        let mut client = WireClient {
            target,
            liveness,
            poll,
            events: events_tx,
            cmd: cmd_rx,
            stop: stop_flag,
            serve_id: None,
            last_seq: EventSeq::ZERO,
            store_sent: false,
        };
        client.run();
    });
    WireHandle {
        events,
        cmd,
        stop,
        thread: Some(thread),
    }
}

struct WireClient {
    target: ConnectTarget,
    liveness: LivenessConfig,
    poll: Duration,
    events: Tx<Event>,
    cmd: Receiver<WireCmd>,
    stop: Arc<AtomicBool>,
    serve_id: Option<ServeId>,
    last_seq: EventSeq,
    store_sent: bool,
}

enum SessionEnd {
    Stop,
    Retry,
    Fatal(String),
}

enum ReadOutcome {
    Frame(String),
    Waiting,
    Closed,
}

struct Conn {
    stream: ServeStream,
    partial: Vec<u8>,
    next_id: u64,
    pending_bars: HashMap<u64, BoardPlace>,
    known_open: Vec<ThreadId>,
    last_rx: Instant,
}

impl Conn {
    fn new(stream: ServeStream) -> Self {
        Self {
            stream,
            partial: Vec::new(),
            next_id: 1,
            pending_bars: HashMap::new(),
            known_open: Vec::new(),
            last_rx: Instant::now(),
        }
    }

    fn send(&mut self, body: &ClientMsg) -> io::Result<u64> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let frame = encode_frame(id, body);
        self.stream.write_all(frame.as_bytes())?;
        Ok(id)
    }

    fn read_line(&mut self) -> ReadOutcome {
        let mut buf = [0u8; 4096];
        loop {
            if let Some(pos) = self.partial.iter().position(|b| *b == b'\n') {
                let raw: Vec<u8> = self.partial.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&raw).into_owned();
                return ReadOutcome::Frame(line);
            }
            if self.partial.len() > MAX_FRAME_BYTES {
                return ReadOutcome::Closed;
            }
            match self.stream.read(&mut buf) {
                Ok(0) => return ReadOutcome::Closed,
                Ok(n) => self.partial.extend_from_slice(&buf[..n]),
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    return ReadOutcome::Waiting;
                }
                Err(_) => return ReadOutcome::Closed,
            }
        }
    }
}

impl WireClient {
    fn run(&mut self) {
        let mut failures: u32 = 0;
        while !self.stop.load(Ordering::SeqCst) {
            match self.run_once() {
                SessionEnd::Stop => return,
                SessionEnd::Fatal(reason) => {
                    let _ = self.events.send(Event::GaveUp(reason));
                    return;
                }
                SessionEnd::Retry => {
                    failures = failures.saturating_add(1);
                    let _ = self.events.send(Event::WireLost { attempt: failures });
                    let delay = backoff(failures.saturating_sub(1));
                    self.sleep_unless_stopped(delay);
                }
            }
        }
    }

    fn run_once(&mut self) -> SessionEnd {
        let stream = match ServeStream::dial(&self.target) {
            Ok(stream) => stream,
            Err(err) if is_fatal_io(&err) => return SessionEnd::Fatal(err.to_string()),
            Err(_) => return SessionEnd::Retry,
        };
        if stream.set_read_timeout(Some(READ_TIMEOUT)).is_err()
            || stream.set_write_timeout(Some(WRITE_TIMEOUT)).is_err()
        {
            return SessionEnd::Retry;
        }
        let mut conn = Conn::new(stream);
        let (serve_id, head_seq, store_name) = match self.handshake(&mut conn) {
            Ok(info) => info,
            Err(end) => return end,
        };

        if let Some(name) = store_name {
            self.store_sent = true;
            let _ = self.events.send(Event::StoreName(name));
        }

        let prev = self.serve_id;
        self.serve_id = Some(serve_id);
        match prev {
            Some(old) if old != serve_id => {
                self.last_seq = head_seq;
                let _ = self.events.send(Event::ServeChanged);
            }
            Some(_) => {
                if let Err(end) = self.replay(&mut conn, serve_id) {
                    return end;
                }
            }
            None => {
                self.last_seq = head_seq;
            }
        }
        let _ = self.events.send(Event::Redialed {
            at: Local::now().time(),
        });

        self.session_loop(&mut conn)
    }

    fn handshake(
        &mut self,
        conn: &mut Conn,
    ) -> Result<(ServeId, EventSeq, Option<String>), SessionEnd> {
        if conn.send(&ClientMsg::Hello { proto: VERSION }).is_err() {
            return Err(SessionEnd::Retry);
        }
        let deadline = Instant::now() + self.liveness.timeout;
        while !self.stop.load(Ordering::SeqCst) {
            match conn.read_line() {
                ReadOutcome::Frame(line) => {
                    conn.last_rx = Instant::now();
                    let frame = match decode_frame::<ServerMsg>(line.trim_end()) {
                        Ok(frame) => frame,
                        Err(FrameError::VersionMismatch { got, expected }) => {
                            return Err(SessionEnd::Fatal(version_mismatch_client(got, expected)));
                        }
                        Err(err) => return Err(SessionEnd::Fatal(err.to_string())),
                    };
                    match frame.body {
                        ServerMsg::Hello {
                            meta,
                            serve_id,
                            head_seq,
                            ..
                        } => {
                            let name = meta.and_then(|m| store_basename(m.store.as_str()));
                            return Ok((serve_id, head_seq, name));
                        }
                        ServerMsg::Error { message } if message == SHUTTING_DOWN => {
                            return Err(SessionEnd::Retry);
                        }
                        ServerMsg::Error { message } => return Err(SessionEnd::Fatal(message)),
                        _ => return Err(SessionEnd::Retry),
                    }
                }
                ReadOutcome::Waiting => {
                    if Instant::now() >= deadline {
                        return Err(SessionEnd::Retry);
                    }
                }
                ReadOutcome::Closed => return Err(SessionEnd::Retry),
            }
        }
        Err(SessionEnd::Stop)
    }

    fn replay(&mut self, conn: &mut Conn, serve_id: ServeId) -> Result<(), SessionEnd> {
        let req_id = conn
            .send(&ClientMsg::Replay {
                serve_id,
                after: self.last_seq,
            })
            .map_err(|_| SessionEnd::Retry)?;
        let deadline = Instant::now() + self.liveness.timeout;
        let mut buffered = Vec::new();
        while !self.stop.load(Ordering::SeqCst) {
            match conn.read_line() {
                ReadOutcome::Frame(line) => {
                    conn.last_rx = Instant::now();
                    let Ok(frame) = decode_frame::<ServerMsg>(line.trim_end()) else {
                        return Err(SessionEnd::Retry);
                    };
                    if frame.id == req_id {
                        match frame.body {
                            ServerMsg::Push { seq, event } => self.handle_push(seq, event),
                            ServerMsg::ReplayEnd { head_seq, .. } => {
                                self.last_seq = self.last_seq.max(head_seq);
                                for (seq, event) in buffered {
                                    self.handle_push(seq, event);
                                }
                                return Ok(());
                            }
                            ServerMsg::Error { .. } => return Err(SessionEnd::Retry),
                            _ => {}
                        }
                    } else if frame.id == 0 {
                        if let ServerMsg::Push { seq, event } = frame.body {
                            buffered.push((seq, event));
                        }
                    }
                }
                ReadOutcome::Waiting => {
                    if Instant::now() >= deadline {
                        return Err(SessionEnd::Retry);
                    }
                }
                ReadOutcome::Closed => return Err(SessionEnd::Retry),
            }
        }
        Err(SessionEnd::Stop)
    }

    fn session_loop(&mut self, conn: &mut Conn) -> SessionEnd {
        if self.poll_all(conn).is_err() {
            return SessionEnd::Retry;
        }
        let mut next_poll = Instant::now() + self.poll;
        while !self.stop.load(Ordering::SeqCst) {
            let mut poll_now = false;
            while let Ok(WireCmd::PollNow) = self.cmd.try_recv() {
                poll_now = true;
            }
            if poll_now || Instant::now() >= next_poll {
                if self.poll_all(conn).is_err() {
                    return SessionEnd::Retry;
                }
                next_poll = Instant::now() + self.poll;
            }
            match conn.read_line() {
                ReadOutcome::Frame(line) => {
                    conn.last_rx = Instant::now();
                    let Ok(frame) = decode_frame::<ServerMsg>(line.trim_end()) else {
                        return SessionEnd::Retry;
                    };
                    if self.handle_frame(conn, frame.id, frame.body).is_err() {
                        return SessionEnd::Retry;
                    }
                }
                ReadOutcome::Waiting => {
                    if self.liveness.expired(conn.last_rx.elapsed()) {
                        return SessionEnd::Retry;
                    }
                }
                ReadOutcome::Closed => return SessionEnd::Retry,
            }
        }
        SessionEnd::Stop
    }

    fn poll_all(&mut self, conn: &mut Conn) -> io::Result<()> {
        conn.send(&ClientMsg::Threads)?;
        conn.send(&ClientMsg::ThreadLive)?;
        conn.send(&ClientMsg::Standing)?;
        let main_id = conn.send(&ClientMsg::Bar { thread: None })?;
        conn.pending_bars.insert(main_id, BoardPlace::Main);
        let open = conn.known_open.clone();
        for id in open {
            let req = conn.send(&ClientMsg::Bar {
                thread: Some(ThreadRef::of(&id)),
            })?;
            conn.pending_bars.insert(req, BoardPlace::Thread(id));
        }
        Ok(())
    }

    fn handle_frame(&mut self, conn: &mut Conn, id: u64, body: ServerMsg) -> io::Result<()> {
        match body {
            ServerMsg::Threads { rows } => {
                let fresh_open: Vec<ThreadId> = rows
                    .iter()
                    .filter(|row| row.state == ThreadRowState::Open)
                    .map(|row| row.id.clone())
                    .collect();
                let new_ids: Vec<ThreadId> = fresh_open
                    .iter()
                    .filter(|tid| !conn.known_open.contains(tid))
                    .cloned()
                    .collect();
                conn.known_open = fresh_open;
                let _ = self.events.send(Event::Threads(rows));
                for tid in new_ids {
                    let req = conn.send(&ClientMsg::Bar {
                        thread: Some(ThreadRef::of(&tid)),
                    })?;
                    conn.pending_bars.insert(req, BoardPlace::Thread(tid));
                }
            }
            ServerMsg::ThreadLive {
                open,
                busy,
                attached,
            } => {
                let _ = self.events.send(Event::Live {
                    open,
                    busy,
                    attached,
                });
            }
            ServerMsg::Standing(standing) => {
                let (blocked, asks) = standing_needs(standing);
                let _ = self.events.send(Event::Standing { blocked, asks });
            }
            ServerMsg::Status {
                report,
                bar: Some(bar),
                ..
            } => {
                let place = if id == BAR_ID {
                    BoardPlace::Main
                } else {
                    conn.pending_bars.remove(&id).unwrap_or(BoardPlace::Main)
                };
                if !self.store_sent && !bar.label.name.is_empty() {
                    self.store_sent = true;
                    let _ = self.events.send(Event::StoreName(bar.label.name.clone()));
                }
                let (status, activity) = status_with_report(Status::from(*bar), &report);
                let _ = self.events.send(Event::Status {
                    place,
                    status: Box::new(status),
                    activity,
                });
            }
            ServerMsg::Push { seq, event } => self.handle_push(seq, event),
            ServerMsg::Heartbeat { seq } => {
                self.last_seq = self.last_seq.max(seq);
            }
            ServerMsg::Error { .. } => {
                conn.pending_bars.remove(&id);
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_push(&mut self, seq: EventSeq, event: PushEvent) {
        if seq <= self.last_seq {
            return;
        }
        self.last_seq = seq;
        match event {
            PushEvent::Blocked {
                thread,
                worker,
                content,
                ..
            } => {
                let _ = self.events.send(Event::Blocked {
                    place: place_of(thread),
                    worker,
                    content,
                });
            }
            PushEvent::Inbox {
                thread,
                report,
                unread,
            } => {
                if let Some(report) = parse_report(&report) {
                    let _ = self.events.send(Event::Inbox {
                        place: place_of(thread),
                        report,
                        unread,
                    });
                }
            }
            PushEvent::Alert { .. } => {}
        }
    }

    fn sleep_unless_stopped(&self, duration: Duration) {
        let end = Instant::now() + duration;
        while !self.stop.load(Ordering::SeqCst) && Instant::now() < end {
            let left = end.saturating_duration_since(Instant::now());
            thread::sleep(left.min(SLEEP_SLICE));
        }
    }
}

fn place_of(thread: Option<ThreadId>) -> BoardPlace {
    thread.map_or(BoardPlace::Main, BoardPlace::Thread)
}

fn standing_needs(standing: Standing) -> (Vec<BlockNeed>, Vec<AskNeed>) {
    let blocked = standing
        .blocked
        .into_iter()
        .map(|item| BlockNeed {
            place: place_of(item.thread),
            worker: item.worker,
            content: item.content,
        })
        .collect();
    let asks = standing
        .asks
        .into_iter()
        .map(|item| AskNeed {
            place: place_of(item.thread),
            content: item.content,
        })
        .collect();
    (blocked, asks)
}

fn parse_report(wire: &WireReport) -> Option<Report> {
    Some(Report {
        from: Sender::parse(&wire.worker).ok()?,
        at: DateTime::parse_from_rfc3339(&wire.at).ok()?.to_utc(),
        status: ReportKind::parse(&wire.status)?,
        text: strip_controls(&wire.text).to_string(),
    })
}

fn store_basename(raw: &str) -> Option<String> {
    let path = Path::new(raw);
    let candidate = match path.file_name().and_then(|n| n.to_str()) {
        Some(".ralph") => path.parent()?.file_name()?.to_str()?,
        Some(name) => name,
        None => return None,
    };
    (!candidate.is_empty()).then(|| candidate.to_string())
}

fn backoff(failures: u32) -> Duration {
    FIRST_DELAY
        .saturating_mul(2u32.saturating_pow(failures.min(6)))
        .min(MAX_DELAY)
}

fn is_fatal_io(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidInput
    )
}
