use super::bar::Live;
use super::one_key::Shown;
use super::redial::{tick, Redial};
use super::{read_push, show, Loss, Push};
use crate::chat::mute::Alerts;
use ralph_core::chat_answer::AnswerTarget;
use ralph_core::serve_access::ConnectTarget;
use ralph_core::serve_event_log::{EventSeq, LivenessConfig, PingToken, ServeId};
use ralph_core::serve_hold_seat::HoldId;
use ralph_server::chat::serve_proto::{
    decode_frame, encode_frame, Bar, CaughtUp, HeardBlockedMap, PushEvent, ServerMsg, SessionMeta,
    TurnCursor,
};
use ralph_server::chat::serve_stream::ServeStream;
use ralph_server::warn::{notice, warn, warn_if_err};
use std::error::Error;
use std::io::{self, BufRead, BufReader, Write};
use std::net::TcpStream;
use std::os::fd::AsRawFd;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

#[cfg(target_os = "macos")]
use libc::{tcp_connection_info as TcpInfo, TCP_CONNECTION_INFO as TCP_INFO_OPTION};
#[cfg(target_os = "linux")]
use libc::{tcp_info as TcpInfo, TCP_INFO as TCP_INFO_OPTION};

#[cfg(target_os = "macos")]
const PEER_GONE_STATES: [u8; 2] = [0, 5];
#[cfg(target_os = "linux")]
const PEER_GONE_STATES: [u8; 2] = [7, 8];

const IDLE_BATCH: usize = 16;
const SERVE_CLOSED: &str = "ralph serve closed the connection. Reconnecting.";

pub(super) enum HoldInput {
    Inline,
    PaneIdle,
    PaneExchange,
}

pub(super) struct Wire {
    pub(super) hold_input: HoldInput,
    pub(super) reader: BufReader<ServeStream>,
    pub(super) partial: Vec<u8>,
    listening: Listening,
    pub(super) shown: Shown,
    pub(super) redial: Redial,
    pub(super) thread_unsure: bool,
    pub(super) live: Live,
    pub(super) meta: Option<SessionMeta>,
    pub(super) serve_id: Option<ServeId>,
    pub(super) last_seq: EventSeq,
    pub(super) last_rx: Instant,
    pub(super) liveness: LivenessConfig,
    pub(super) next_ping: PingToken,
    pub(super) seen: Seen,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Seen {
    pub(super) request: u64,
    pub(super) frames: TurnCursor,
    pub(super) hold: Option<HoldId>,
}

#[derive(Debug, PartialEq, Eq)]
enum Listening {
    Open,
    Ended,
}

impl Wire {
    pub(super) fn new(stream: impl Into<ServeStream>) -> Self {
        Self {
            hold_input: HoldInput::Inline,
            reader: BufReader::new(stream.into()),
            partial: Vec::new(),
            listening: Listening::Open,
            shown: Shown::default(),
            redial: Redial::Off,
            thread_unsure: false,
            live: Live::default(),
            meta: None,
            serve_id: None,
            last_seq: EventSeq::ZERO,
            last_rx: Instant::now(),
            liveness: LivenessConfig::default(),
            next_ping: PingToken(1),
            seen: Seen::default(),
        }
    }

    pub(super) fn touch(&mut self) {
        self.last_rx = Instant::now();
    }

    pub(super) fn liveness_expired(&self, now: Instant) -> bool {
        self.liveness
            .expired(now.saturating_duration_since(self.last_rx))
    }

    pub(super) fn mark_dead(&mut self) {
        self.listening = Listening::Ended;
    }

    pub(super) fn ended(&self) -> bool {
        self.listening == Listening::Ended
    }

    pub(super) fn next_ping_token(&mut self) -> PingToken {
        let token = self.next_ping;
        self.next_ping = token.next();
        token
    }

    pub(super) fn heard(&self) -> &HeardBlockedMap {
        &self.shown.blocked
    }

    pub(super) fn hear(&mut self, msg: &ServerMsg) {
        match msg {
            ServerMsg::Push {
                event:
                    PushEvent::Blocked {
                        thread,
                        label,
                        worker,
                        content,
                    },
                ..
            } => {
                let key = (thread.clone(), AnswerTarget::Worker(worker.clone()));
                self.shown.labels.extend(thread.clone().zip(label.clone()));
                if let Some(content) = content {
                    self.shown.blocked.insert(key, content.clone());
                } else if self.shown.blocked.remove(&key).is_some() {
                    self.shown.settled = Some(worker.clone());
                }
            }
            ServerMsg::ChatAsk {
                thread,
                label,
                content,
            } => {
                let key = (thread.clone(), AnswerTarget::Chat);
                self.shown.labels.extend(thread.clone().zip(label.clone()));
                self.shown.blocked.insert(key, content.clone());
            }
            _ => {}
        }
    }

    pub(super) fn hear_caught_up(&mut self, item: &CaughtUp) {
        match item {
            CaughtUp::Blocked {
                thread,
                label,
                worker,
                content,
            } => {
                let key = (thread.clone(), AnswerTarget::Worker(worker.clone()));
                self.shown.labels.extend(thread.clone().zip(label.clone()));
                if let Some(content) = content {
                    self.shown.blocked.insert(key, content.clone());
                } else if self.shown.blocked.remove(&key).is_some() {
                    self.shown.settled = Some(worker.clone());
                }
            }
            CaughtUp::ChatAsk {
                thread,
                label,
                content,
            } => {
                let key = (thread.clone(), AnswerTarget::Chat);
                self.shown.labels.extend(thread.clone().zip(label.clone()));
                self.shown.blocked.insert(key, content.clone());
            }
        }
    }

    pub(super) fn replace(&mut self, next: Wire) {
        let same_boot =
            self.serve_id.is_none() || next.serve_id.is_none() || self.serve_id == next.serve_id;
        let shown = if same_boot {
            std::mem::take(&mut self.shown)
        } else {
            Shown::default()
        };
        let last_seq = if same_boot {
            self.last_seq.max(next.last_seq)
        } else {
            next.last_seq
        };
        let live = std::mem::take(&mut self.live).over_a_new_wire();
        let meta = next.meta.or_else(|| self.meta.take());
        let liveness = self.liveness;
        let serve_id = next.serve_id.or(self.serve_id);
        let hold_input = match self.hold_input {
            HoldInput::Inline => HoldInput::Inline,
            HoldInput::PaneIdle | HoldInput::PaneExchange => HoldInput::PaneIdle,
        };
        *self = Wire {
            hold_input,
            shown,
            live,
            meta,
            serve_id,
            last_seq,
            liveness,
            last_rx: Instant::now(),
            ..next
        };
    }

    pub(super) fn bar(&self) -> Option<&Bar> {
        self.live
            .facts()
            .filter(|_| self.listening == Listening::Open)
    }

    pub(super) fn fresh_bar(&self) -> Option<&Bar> {
        self.live
            .fresh_facts()
            .filter(|_| self.listening == Listening::Open)
    }

    fn poll_bar(&mut self, now: Instant) {
        if self.ended() {
            return;
        }
        if let Some(frame) = self.live.request(now) {
            let _ = self.send(&frame);
        }
    }

    pub(super) fn next_envelope_filtered(
        &mut self,
    ) -> Result<Option<(u64, ServerMsg)>, Box<dyn Error>> {
        let Some((id, msg)) = next_envelope(&mut self.reader, &mut self.partial)? else {
            return Ok(None);
        };
        self.last_rx = Instant::now();
        if self.live.takes(id, &msg)
            || matches!(msg, ServerMsg::Heartbeat { .. } | ServerMsg::Pong { .. })
        {
            return Ok(None);
        }
        Ok(Some((id, msg)))
    }

    pub(super) fn next(&mut self) -> Result<Option<ServerMsg>, Box<dyn Error>> {
        let Some((id, msg)) = self.next_envelope_filtered()? else {
            return Ok(None);
        };
        if !self.accepts_hold_frame(id, &msg) {
            return Ok(None);
        }
        if id == self.seen.request && msg.counts() {
            self.seen.frames.0 += 1;
        }
        if let ServerMsg::Holding { hold_id } = &msg {
            self.seen.hold = Some(*hold_id);
        }
        if let ServerMsg::Push { seq, .. } = &msg {
            if *seq <= self.last_seq {
                return Ok(None);
            }
            self.last_seq = *seq;
        }
        self.hear(&msg);
        Ok(Some(msg))
    }

    fn accepts_hold_frame(&self, id: u64, msg: &ServerMsg) -> bool {
        if matches!(self.hold_input, HoldInput::Inline) {
            return true;
        }
        let current = matches!(self.hold_input, HoldInput::PaneExchange) && id == self.seen.request;
        match msg {
            ServerMsg::Holding { .. } | ServerMsg::HoldGone { .. } => current,
            ServerMsg::HoldProgress { .. } => current && self.seen.hold.is_some(),
            _ => true,
        }
    }

    pub(super) fn send(&mut self, frame: &str) -> Result<(), Box<dyn Error>> {
        if self.ended() || self.tcp_peer_closed() {
            return Err(Loss::Unsent.into());
        }
        self.reader
            .get_mut()
            .write_all(frame.as_bytes())
            .map_err(|e| match e.kind() {
                io::ErrorKind::BrokenPipe | io::ErrorKind::NotConnected => Loss::Unsent.into(),
                _ => e.into(),
            })
    }

    fn tcp_peer_closed(&self) -> bool {
        match self.reader.get_ref() {
            ServeStream::Tcp(stream) => tcp_peer_gone(stream),
            ServeStream::Unix(_) => false,
        }
    }

    pub(super) fn drain_idle(&mut self) -> Vec<IdleStep> {
        if self.ended() {
            return Vec::new();
        }
        let steps = match self.reader.get_ref().set_nonblocking(true) {
            Ok(()) => drain(|| idle_step(self.next()), IDLE_BATCH),
            Err(error) => vec![idle_step(Err(error.into()))],
        };
        warn_if_err(
            self.reader.get_ref().set_nonblocking(false),
            "Failed to restore the connection",
        );
        if matches!(steps.last(), Some(IdleStep::End(_))) {
            self.listening = Listening::Ended;
        }
        steps
    }

    pub(super) fn end_on_bar_timeout(&mut self, now: Instant) -> Option<IdleStep> {
        if self.listening == Listening::Open
            && (self.live.timed_out(now) || self.liveness_expired(now))
        {
            self.listening = Listening::Ended;
            return Some(IdleStep::End(Ended::ServeClosed));
        }
        None
    }
}

fn tcp_peer_gone(stream: &TcpStream) -> bool {
    let state = unsafe {
        let mut info: TcpInfo = std::mem::zeroed();
        let mut len = std::mem::size_of_val(&info) as libc::socklen_t;
        let rc = libc::getsockopt(
            stream.as_raw_fd(),
            libc::IPPROTO_TCP,
            TCP_INFO_OPTION,
            (&raw mut info).cast(),
            &mut len,
        );
        (rc == 0).then_some(info.tcpi_state)
    };
    state.is_some_and(|state| PEER_GONE_STATES.contains(&state))
}

pub(super) fn lock(wire: &Mutex<Wire>) -> MutexGuard<'_, Wire> {
    wire.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn listen(wire: &Mutex<Wire>, target: &ConnectTarget, alert: &Alerts) {
    let steps = {
        let (mut wire, now) = (lock(wire), Instant::now());
        let steps = tick(&mut wire, target, now);
        wire.poll_bar(now);
        steps
    };
    for step in steps {
        match step {
            IdleStep::Show(push) => show(alert, push),
            IdleStep::Stray(msg) => warn(format!(
                "Unexpected frame at the idle prompt: {}",
                encode_frame(0, &msg).trim_end()
            )),
            IdleStep::Quiet => {}
            IdleStep::End(Ended::ServeClosed) => notice(SERVE_CLOSED),
            IdleStep::End(Ended::Failed(reason)) => warn(format!(
                "Stopped reading ralph serve at the idle prompt: {reason}"
            )),
            IdleStep::Reconnected => notice("reconnected"),
            IdleStep::GaveUp(reason) => warn(format!(
                "Could not reconnect to ralph serve: {reason}. The next command reconnects."
            )),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Ended {
    ServeClosed,
    Failed(String),
}

pub(super) enum IdleStep {
    Show(Push),
    Stray(ServerMsg),
    Quiet,
    End(Ended),
    Reconnected,
    GaveUp(String),
}

pub(super) fn next_frame(
    reader: &mut impl BufRead,
    partial: &mut Vec<u8>,
) -> Result<Option<ServerMsg>, Box<dyn Error>> {
    Ok(next_envelope(reader, partial)?.map(|(_, msg)| msg))
}

fn next_envelope(
    reader: &mut impl BufRead,
    partial: &mut Vec<u8>,
) -> Result<Option<(u64, ServerMsg)>, Box<dyn Error>> {
    match reader.read_until(b'\n', partial) {
        Ok(0) => Err(Loss::Unanswered.into()),
        Ok(_) if partial.ends_with(b"\n") => {
            let frame = decode_frame::<ServerMsg>(std::str::from_utf8(partial)?.trim_end())?;
            partial.clear();
            Ok(Some((frame.id, frame.body)))
        }
        Ok(_) => Ok(None),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(None)
        }
        Err(e) if e.kind() == io::ErrorKind::ConnectionReset => Err(Loss::Unanswered.into()),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn idle_step(read: Result<Option<ServerMsg>, Box<dyn Error>>) -> IdleStep {
    match read {
        Ok(Some(msg)) => match read_push(&msg) {
            Some(push) => IdleStep::Show(push),
            None => IdleStep::Stray(msg),
        },
        Ok(None) => IdleStep::Quiet,
        Err(error) if error.is::<Loss>() => IdleStep::End(Ended::ServeClosed),
        Err(error) => IdleStep::End(Ended::Failed(error.to_string())),
    }
}

fn drain(mut next: impl FnMut() -> IdleStep, batch: usize) -> Vec<IdleStep> {
    let mut steps = Vec::new();
    while steps.len() < batch {
        let step = next();
        if matches!(step, IdleStep::Quiet) {
            break;
        }
        let ended = matches!(step, IdleStep::End(_));
        steps.push(step);
        if ended {
            break;
        }
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::super::{Loss, Origin};
    use super::*;
    use ralph_core::worker::{BlockedContent, PermissionOption, WorkerId};
    use ralph_server::chat::serve_proto::{encode_frame, WireReport};
    use std::collections::VecDeque;
    use std::io::{self, BufRead, BufReader, Read};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::os::unix::net::UnixStream;

    fn holding(id: u64) -> ServerMsg {
        ServerMsg::Holding {
            hold_id: HoldId(std::num::NonZeroU64::new(id).unwrap()),
        }
    }

    fn progress() -> ServerMsg {
        ServerMsg::HoldProgress {
            workers: Vec::new(),
        }
    }

    fn feed(
        wire: &mut Wire,
        server: &mut UnixStream,
        id: u64,
        msg: ServerMsg,
    ) -> Option<ServerMsg> {
        server.write_all(encode_frame(id, &msg).as_bytes()).unwrap();
        wire.next().unwrap()
    }

    fn request(wire: &mut Wire, id: u64) {
        wire.seen = Seen {
            request: id,
            ..Seen::default()
        };
        wire.hold_input = HoldInput::PaneExchange;
    }

    #[test]
    fn old_hold_frames_cannot_replace_a_new_hold() {
        let (client, mut server) = UnixStream::pair().unwrap();
        let mut wire = Wire::new(client);
        request(&mut wire, 1);
        assert!(matches!(
            feed(&mut wire, &mut server, 1, holding(1)),
            Some(ServerMsg::Holding { .. })
        ));
        request(&mut wire, 2);
        assert!(matches!(
            feed(&mut wire, &mut server, 2, holding(2)),
            Some(ServerMsg::Holding { .. })
        ));
        let current_hold = wire.seen.hold;
        assert!(current_hold.is_some());
        let old_ack = feed(&mut wire, &mut server, 1, holding(1));
        let seen_after_old_ack = wire.seen.hold;
        let old_facts = feed(&mut wire, &mut server, 1, progress());
        let old_gone = feed(
            &mut wire,
            &mut server,
            1,
            ServerMsg::HoldGone {
                report: ralph_core::serve_hold_seat::HoldReport::Kept,
            },
        );
        assert_eq!(
            (
                old_ack.is_some(),
                seen_after_old_ack,
                old_facts.is_some(),
                old_gone.is_some()
            ),
            (false, current_hold, false, false),
            "old acknowledgement, hold, facts, gone"
        );
        assert!(matches!(
            feed(&mut wire, &mut server, 2, progress()),
            Some(ServerMsg::HoldProgress { .. })
        ));
    }

    #[test]
    fn pane_hold_requires_acknowledgement_and_resume_requires_a_new_one() {
        let (client, mut server) = UnixStream::pair().unwrap();
        let mut wire = Wire::new(client);
        request(&mut wire, 3);
        assert!(feed(&mut wire, &mut server, 3, progress()).is_none());
        assert!(matches!(
            feed(&mut wire, &mut server, 3, holding(3)),
            Some(ServerMsg::Holding { .. })
        ));
        assert!(matches!(
            feed(&mut wire, &mut server, 3, progress()),
            Some(ServerMsg::HoldProgress { .. })
        ));
        let (client, mut server) = UnixStream::pair().unwrap();
        wire.replace(Wire::new(client));
        assert!(matches!(wire.hold_input, HoldInput::PaneIdle));
        request(&mut wire, 3);
        assert!(feed(&mut wire, &mut server, 3, progress()).is_none());
        assert!(matches!(
            feed(&mut wire, &mut server, 3, holding(3)),
            Some(ServerMsg::Holding { .. })
        ));
        assert!(matches!(
            feed(&mut wire, &mut server, 3, progress()),
            Some(ServerMsg::HoldProgress { .. })
        ));
        request(&mut wire, 4);
        assert!(matches!(
            feed(
                &mut wire,
                &mut server,
                4,
                ServerMsg::HoldGone {
                    report: ralph_core::serve_hold_seat::HoldReport::Read
                }
            ),
            Some(ServerMsg::HoldGone { .. })
        ));
    }

    #[test]
    fn pane_idle_and_replacement_ignore_late_hold_frames() {
        let (client, mut server) = UnixStream::pair().unwrap();
        let mut wire = Wire::new(client);
        request(&mut wire, 5);
        assert!(matches!(
            feed(&mut wire, &mut server, 5, holding(5)),
            Some(ServerMsg::Holding { .. })
        ));
        wire.hold_input = HoldInput::PaneIdle;
        assert!(feed(&mut wire, &mut server, 5, progress()).is_none());
        let (client, mut next) = UnixStream::pair().unwrap();
        wire.replace(Wire::new(client));
        assert!(matches!(wire.hold_input, HoldInput::PaneIdle));
        assert!(feed(&mut wire, &mut next, 5, holding(5)).is_none());
        assert!(feed(&mut wire, &mut next, 5, progress()).is_none());
    }

    #[test]
    fn pane_pushes_and_inline_hold_frames_remain_unchanged() {
        let (client, mut server) = UnixStream::pair().unwrap();
        let mut wire = Wire::new(client);
        wire.hold_input = HoldInput::PaneIdle;
        assert!(matches!(
            feed(&mut wire, &mut server, 0, blocked(1, "w1", None)),
            Some(ServerMsg::Push { .. })
        ));
        wire.hold_input = HoldInput::Inline;
        assert!(matches!(
            feed(&mut wire, &mut server, 8, progress()),
            Some(ServerMsg::HoldProgress { .. })
        ));
        assert!(matches!(
            feed(&mut wire, &mut server, 8, holding(8)),
            Some(ServerMsg::Holding { .. })
        ));
    }

    fn loss_of(sent: Result<(), Box<dyn Error>>) -> Option<Loss> {
        sent.err()
            .and_then(|error| error.downcast_ref::<Loss>().copied())
    }

    #[test]
    fn a_send_after_the_idle_eof_is_unsent() {
        let (client, server) = UnixStream::pair().unwrap();
        let mut wire = Wire::new(client);
        server.shutdown(Shutdown::Write).unwrap();
        assert!(matches!(
            wire.drain_idle()[..],
            [IdleStep::End(Ended::ServeClosed)]
        ));
        assert_eq!(loss_of(wire.send("late\n")), Some(Loss::Unsent));
    }

    fn closed_after(frame: &str) -> TcpStream {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        server.write_all(frame.as_bytes()).unwrap();
        assert!(!tcp_peer_gone(&client));
        drop(server);
        let end = Instant::now() + std::time::Duration::from_secs(5);
        while !tcp_peer_gone(&client) {
            assert!(Instant::now() < end, "the peer close never arrived");
            std::thread::yield_now();
        }
        client
    }

    #[test]
    fn a_send_after_the_tcp_peer_closed_behind_an_unread_frame_is_unsent() {
        let token = PingToken(1);
        let mut wire = Wire::new(closed_after(&encode_frame(
            u64::MAX,
            &ServerMsg::Pong { token },
        )));
        assert_eq!(loss_of(wire.send("late\n")), Some(Loss::Unsent));
    }

    #[test]
    fn a_send_on_an_open_tcp_wire_goes_out() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        Wire::new(client).send("now\n").unwrap();
        let mut sent = String::new();
        BufReader::new(server).read_line(&mut sent).unwrap();
        assert_eq!(sent, "now\n");
    }

    #[test]
    fn a_send_on_an_open_wire_goes_out() {
        let (client, server) = UnixStream::pair().unwrap();
        Wire::new(client).send("now\n").unwrap();
        let mut sent = String::new();
        BufReader::new(server).read_line(&mut sent).unwrap();
        assert_eq!(sent, "now\n");
    }

    fn shown(step: IdleStep) -> Option<Push> {
        match step {
            IdleStep::Show(push) => Some(push),
            _ => None,
        }
    }

    fn line(text: &str) -> Option<Push> {
        Some(Push {
            line: text.into(),
            ..Push::default()
        })
    }

    fn pushed(msg: ServerMsg) -> Option<Push> {
        shown(idle_step(Ok(Some(msg))))
    }

    fn blocked(seq: u64, worker: &str, content: Option<BlockedContent>) -> ServerMsg {
        ServerMsg::Push {
            seq: EventSeq(seq),
            event: PushEvent::Blocked {
                thread: None,
                label: None,
                worker: WorkerId::parse(worker).unwrap(),
                content,
            },
        }
    }

    fn chat_ask(content: BlockedContent) -> ServerMsg {
        ServerMsg::ChatAsk {
            thread: None,
            label: None,
            content,
        }
    }

    fn bash_ask() -> BlockedContent {
        BlockedContent {
            request_id: "r1".into(),
            tool: "Bash".into(),
            summary: "ls".into(),
            options: vec![PermissionOption {
                option_id: "allow_once".into(),
                name: "Allow once".into(),
                kind: "allow_once".into(),
            }],
            pending: Vec::new(),
        }
    }

    fn heard_at_idle(frames: &[ServerMsg]) -> (Wire, UnixStream) {
        let (client, mut server) = UnixStream::pair().unwrap();
        let mut wire = Wire::new(client);
        for frame in frames {
            server.write_all(encode_frame(0, frame).as_bytes()).unwrap();
        }
        wire.drain_idle();
        (wire, server)
    }

    fn only(worker: &str) -> HeardBlockedMap {
        HeardBlockedMap::from([(
            (None, AnswerTarget::Worker(WorkerId::parse(worker).unwrap())),
            bash_ask(),
        )])
    }

    #[test]
    fn a_blocked_frame_read_at_idle_is_heard() {
        let (wire, _server) = heard_at_idle(&[
            blocked(1, "w1", Some(bash_ask())),
            blocked(2, "w2", Some(bash_ask())),
            blocked(3, "w1", None),
        ]);
        assert_eq!(wire.heard(), &only("w2"));
    }

    #[test]
    fn a_new_wire_keeps_what_the_old_one_heard() {
        let (mut wire, _server) = heard_at_idle(&[blocked(1, "w1", Some(bash_ask()))]);
        let (client, _next) = UnixStream::pair().unwrap();
        wire.replace(Wire::new(client));
        assert_eq!(wire.heard(), &only("w1"));
    }

    #[test]
    fn a_pushed_inbox_frame_at_the_idle_prompt_is_shown() {
        let inbox = ServerMsg::Push {
            seq: EventSeq(1),
            event: PushEvent::Inbox {
                thread: None,
                report: WireReport {
                    worker: "external:stub".into(),
                    at: "2026-12-04T00:00:00Z".into(),
                    status: "report".into(),
                    text: "STUBREPORT\n".into(),
                },
                unread: 1,
            },
        };
        assert_eq!(
            pushed(inbox),
            line("main/external:stub report (1 unread): STUBREPORT").map(|push| Push {
                origin: Origin::Inbox,
                ..push
            })
        );
    }

    #[test]
    fn a_settled_worker_ask_at_the_idle_prompt_is_shown() {
        assert_eq!(
            pushed(blocked(1, "w1", None)),
            line("w1 permission settled")
        );
    }

    #[test]
    fn a_held_chat_ask_at_the_idle_prompt_is_shown_with_its_request_id() {
        assert_eq!(
            pushed(chat_ask(bash_ask())),
            line(
                "\u{2502} Permission (@chat \u{b7} Bash): ls\n\u{2502}   [y] allow once\n\u{2502}   /answer @chat r1 allow_once"
            )
        );
    }

    #[test]
    fn a_reply_frame_with_no_request_is_stray() {
        let step = idle_step(Ok(Some(ServerMsg::TurnDone)));
        assert!(matches!(step, IdleStep::Stray(ServerMsg::TurnDone)));
    }

    #[test]
    fn a_closed_connection_ends_listening_once() {
        let step = idle_step(Err(Loss::Unanswered.into()));
        assert!(matches!(step, IdleStep::End(Ended::ServeClosed)));
        let failed = idle_step(Err("boom".into()));
        assert!(matches!(
            failed,
            IdleStep::End(ended) if ended == Ended::Failed("boom".into())
        ));
        let mut reads = 0;
        let steps = drain(
            || {
                reads += 1;
                IdleStep::End(Ended::ServeClosed)
            },
            4,
        );
        assert!(matches!(steps[..], [IdleStep::End(Ended::ServeClosed)]));
        assert_eq!(reads, 1);
    }

    #[test]
    fn draining_stops_at_the_first_quiet_read() {
        let mut reads = VecDeque::from([
            IdleStep::Stray(ServerMsg::TurnDone),
            IdleStep::Quiet,
            IdleStep::Stray(ServerMsg::TurnDone),
        ]);
        let steps = drain(|| reads.pop_front().unwrap_or(IdleStep::Quiet), 8);
        assert!(matches!(steps[..], [IdleStep::Stray(ServerMsg::TurnDone)]));
        assert_eq!(reads.len(), 1);
    }

    #[test]
    fn draining_takes_no_more_than_one_batch_per_tick() {
        let mut reads = 0;
        let steps = drain(
            || {
                reads += 1;
                IdleStep::Show(Push {
                    line: reads.to_string(),
                    ..Push::default()
                })
            },
            3,
        );
        let lines: Vec<String> = steps
            .into_iter()
            .filter_map(shown)
            .map(|push| push.line)
            .collect();
        assert_eq!(lines, ["1", "2", "3"]);
        assert_eq!(reads, 3);
    }

    struct Chunks(VecDeque<io::Result<Vec<u8>>>);

    impl Read for Chunks {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let Some(chunk) = self.0.pop_front() else {
                return Ok(0);
            };
            let chunk = chunk?;
            buf[..chunk.len()].copy_from_slice(&chunk);
            Ok(chunk.len())
        }
    }

    #[test]
    fn a_frame_split_inside_a_character_is_decoded_whole() {
        let frame = encode_frame(0, &ServerMsg::Notice { text: "é".into() }).into_bytes();
        let split = frame.iter().position(|byte| !byte.is_ascii()).unwrap_or(0) + 1;
        let mut reader = BufReader::new(Chunks(VecDeque::from([
            Ok(frame[..split].to_vec()),
            Err(io::ErrorKind::WouldBlock.into()),
            Ok(frame[split..].to_vec()),
        ])));
        let mut partial = Vec::new();
        let first = next_frame(&mut reader, &mut partial);
        assert!(matches!(first, Ok(None)));
        let second = next_frame(&mut reader, &mut partial);
        assert!(matches!(second, Ok(Some(ServerMsg::Notice { text })) if text == "é"));
    }
}
