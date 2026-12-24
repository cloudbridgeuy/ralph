use super::clients::{write_frame, Clients, Writer};
use super::recording::Recording;
use super::ServeLog;
use crate::chat::thread::label_in;
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_socket::MAX_FRAME_BYTES;
use ralph_core::chat_thinking::{Thought, ThoughtText};
use ralph_core::serve_log::{Scope, ServeEvent};
use ralph_core::turn_event::{TurnEvent, TurnSink};
use ralph_server::chat::host::HostEvent;
use ralph_server::chat::serve_proto::{push_inbox_event, turn_frame, PushEvent, ServerMsg};
use ralph_server::chat::session::{Emit, Event};
use ralph_server::warn::warn_if_err;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

enum Route {
    Bound(ServerMsg),
    All(PushEvent),
}

fn event_route(key: &SessionKey, dir: &Path, event: Event) -> Route {
    match event {
        Event::Notice(text) => Route::Bound(ServerMsg::Notice { text }),
        Event::Blocked(notice) => Route::All(PushEvent::Alert {
            thread: match key {
                SessionKey::Main => None,
                SessionKey::Thread(id) => Some(label_in(dir, id)),
            },
            notice,
        }),
    }
}

pub(super) fn session_events(
    key: SessionKey,
    dir: &Path,
    sink: Arc<SocketSink>,
    clients: Arc<Clients>,
) -> Emit {
    let dir = dir.to_path_buf();
    Arc::new(move |event| match event_route(&key, &dir, event) {
        Route::Bound(msg) => sink.notify(msg),
        Route::All(event) => {
            clients.push_event(event);
        }
    })
}

pub(super) fn inbox_sink(key: SessionKey, deliver: impl Fn(PushEvent)) -> impl Fn(HostEvent) {
    move |event| {
        if let HostEvent::Fresh { fresh, unread } = event {
            for report in fresh {
                deliver(push_inbox_event(&key, report, unread));
            }
        }
    }
}

pub(super) fn logged_inbox_sink(
    key: SessionKey,
    log: ServeLog,
    deliver: impl Fn(PushEvent),
) -> impl Fn(HostEvent) {
    let sink = inbox_sink(key.clone(), deliver);
    move |event| {
        if let HostEvent::Fresh { fresh, unread } = &event {
            for report in fresh {
                for worker in report.from.workers() {
                    log.emit(
                        Scope::Session(key.clone()),
                        ServeEvent::Reported(worker, report.status, *unread),
                    );
                }
            }
        }
        sink(event);
    }
}

#[derive(Default)]
pub(super) struct SocketSink {
    bound: Mutex<Option<(u64, Writer)>>,
    recording: Mutex<Option<Arc<Recording>>>,
}

impl SocketSink {
    fn lock(&self) -> MutexGuard<'_, Option<(u64, Writer)>> {
        self.bound
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(super) fn bind(&self, id: u64, writer: Writer) {
        *self.lock() = Some((id, writer));
    }

    pub(super) fn unbind(&self) {
        self.lock().take();
    }

    pub(super) fn start(&self, request: u64, sent: &str) {
        let fresh = Arc::new(Recording::new(request, sent));
        let mut recorded = self.recorded();
        if let Some(old) = recorded.as_ref() {
            old.chain(&fresh);
        }
        *recorded = Some(fresh);
    }

    fn recorded(&self) -> MutexGuard<'_, Option<Arc<Recording>>> {
        self.recording
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(super) fn recording(&self) -> Option<Arc<Recording>> {
        self.recorded().clone()
    }

    pub(super) fn playing(&self, wanted: Option<u64>) -> Option<Arc<Recording>> {
        self.recording()
            .filter(|recording| recording.plays_for(wanted))
    }

    pub(super) fn record(&self, msg: ServerMsg) {
        let delivered = self.send(&msg);
        if let Some(recording) = self.recording() {
            recording.push(msg, delivered);
        }
    }

    fn notify(&self, msg: ServerMsg) {
        let Some((id, writer)) = self.lock().clone() else {
            return;
        };
        if self.recording().is_some_and(|recording| recording.runs(id)) {
            self.record(msg);
        } else {
            let sent = write_frame(&writer, 0, &msg);
            if !sent.as_ref().is_err_and(super::clients::reported) {
                warn_if_err(sent, "Failed to send a notice");
            }
        }
    }

    pub(super) fn ask(&self, frame: &ServerMsg) -> bool {
        let sent = self.send(frame);
        let watched = self
            .recording()
            .is_some_and(|recording| recording.ask(frame));
        sent || watched
    }

    pub(super) fn send(&self, msg: &ServerMsg) -> bool {
        let bound = self.lock().clone();
        bound.is_some_and(|(id, writer)| write_frame(&writer, id, msg).is_ok())
    }
}

impl TurnSink for SocketSink {
    fn emit(&self, event: TurnEvent) {
        match event {
            TurnEvent::Thinking(Thought::Chunk(text))
                if text.as_str().len() > MAX_FRAME_BYTES / 8 =>
            {
                let mut remaining = text.as_str();
                while !remaining.is_empty() {
                    let end =
                        remaining.floor_char_boundary((MAX_FRAME_BYTES / 8).min(remaining.len()));
                    let (chunk, rest) = remaining.split_at(end);
                    if let Some(chunk) = ThoughtText::parse(chunk) {
                        self.send(&turn_frame(TurnEvent::Thinking(Thought::Chunk(chunk))));
                    }
                    remaining = rest;
                }
            }
            TurnEvent::Thinking(thought) => {
                self.send(&turn_frame(TurnEvent::Thinking(thought)));
            }
            event => self.record(turn_frame(event)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::thread::{ensure, thread_dir, write_meta};
    use ralph_core::chat_thread::ThreadId;
    use ralph_core::chat_thread::ThreadLabel;
    use ralph_core::worker::Report;
    use ralph_server::chat::serve_proto::{decode_frame, hello_reply, VERSION};
    use std::cell::RefCell;

    #[test]
    fn thinking_frames_fit_and_bypass_replay() -> Result<(), Box<dyn std::error::Error>> {
        use ralph_core::chat_socket::MAX_FRAME_BYTES;
        use ralph_core::chat_thinking::{Thought, ThoughtText};

        let sink = SocketSink::default();
        let buffer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let writer: Writer = buffer.clone();
        sink.bind(9, writer);
        sink.start(9, "request");
        let original = "世\"\\".repeat(MAX_FRAME_BYTES / 6);
        let text = ThoughtText::parse(&original).ok_or("empty thought")?;
        sink.emit(TurnEvent::Thinking(Thought::Chunk(text)));
        sink.emit(TurnEvent::Thinking(Thought::End));
        let bytes = buffer.lock().map_err(|_| "poisoned buffer")?.clone();
        let mut joined = String::new();
        let mut ends = 0;
        for line in std::str::from_utf8(&bytes)?.lines() {
            assert!(line.len() <= MAX_FRAME_BYTES);
            let frame = decode_frame::<ServerMsg>(line)?;
            match frame.body {
                ServerMsg::Turn {
                    event: TurnEvent::Thinking(Thought::Chunk(text)),
                } => {
                    assert!(text.as_str().len() <= MAX_FRAME_BYTES / 8);
                    joined.push_str(text.as_str());
                }
                ServerMsg::Turn {
                    event: TurnEvent::Thinking(Thought::End),
                } => ends += 1,
                _ => panic!("unexpected frame"),
            }
        }
        assert_eq!(joined, original);
        assert_eq!(ends, 1);
        sink.emit(TurnEvent::Stderr("normal sentinel".into()));
        sink.unbind();
        let dropped = ThoughtText::parse("disconnected sentinel").ok_or("empty thought")?;
        sink.emit(TurnEvent::Thinking(Thought::Chunk(dropped)));
        sink.emit(TurnEvent::Thinking(Thought::End));
        super::super::recording::end_turn(Some(&sink), || Ok(()), Ok(ServerMsg::TurnDone));
        let replay = Arc::new(Mutex::new(Vec::<u8>::new()));
        let replay_writer: Writer = replay.clone();
        let mode = ralph_server::chat::serve_proto::WatchMode::Rebind {
            request: 9,
            from: ralph_core::turn_log::TurnCursor(0),
        };
        super::super::recording::watch(&sink, mode, 10, &replay_writer, Vec::new)?;
        let replay = replay.lock().map_err(|_| "poisoned replay")?;
        let replay = std::str::from_utf8(&replay)?;
        assert!(!replay.contains("disconnected sentinel"));
        assert!(!replay.contains("Thinking"));
        assert!(!replay.contains('世'));
        assert!(replay.contains("normal sentinel"));
        Ok(())
    }

    fn frames(buffer: &Mutex<Vec<u8>>) -> Vec<(u64, serde_json::Value)> {
        let bytes = buffer.lock().unwrap();
        std::str::from_utf8(&bytes)
            .unwrap()
            .lines()
            .map(|line| {
                let frame = decode_frame::<ServerMsg>(line).unwrap();
                (frame.id, serde_json::to_value(frame.body).unwrap())
            })
            .skip(1)
            .collect()
    }

    #[test]
    fn a_notice_goes_to_the_bound_writer_and_a_block_to_all_clients() {
        let clients = Arc::new(Clients::default());
        let sink = Arc::new(SocketSink::default());
        let [bound, other] = [(); 2].map(|()| {
            let buffer = Arc::new(Mutex::new(Vec::<u8>::new()));
            let writer: Writer = buffer.clone();
            clients.greet(&writer, 1, &hello_reply(VERSION)).unwrap();
            (buffer, writer)
        });
        sink.start(9, "go");
        sink.bind(9, bound.1.clone());
        let side = SessionKey::Thread(ThreadId::parse("side").unwrap());
        let emit = session_events(
            side,
            Path::new("absent"),
            Arc::clone(&sink),
            Arc::clone(&clients),
        );
        emit(Event::Notice("run line".into()));
        emit(Event::Blocked("w1 is blocked".into()));
        let alert = serde_json::json!({
            "type": "push",
            "seq": 1,
            "event": {"kind": "alert", "thread": "side", "notice": "w1 is blocked"}
        });
        assert_eq!(
            frames(&bound.0),
            [
                (9, serde_json::json!({"type": "notice", "text": "run line"})),
                (0, alert.clone())
            ]
        );
        assert_eq!(frames(&other.0), [(0, alert)]);
        sink.unbind();
        emit(Event::Notice("dropped".into()));
        assert_eq!(frames(&bound.0).len(), 2);
    }

    fn notices(start: impl FnOnce(&SocketSink)) -> Vec<u64> {
        let sink = SocketSink::default();
        start(&sink);
        let buffer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let writer: Writer = buffer.clone();
        sink.bind(9, writer);
        sink.notify(ServerMsg::Notice { text: "x".into() });
        let bytes = buffer.lock().unwrap().clone();
        String::from_utf8(bytes)
            .unwrap()
            .lines()
            .map(|line| decode_frame::<ServerMsg>(line).unwrap().id)
            .collect()
    }

    #[test]
    fn a_notice_outside_a_turn_has_no_request_id() {
        assert_eq!(notices(|_| ()), [0], "no turn yet");
        assert_eq!(notices(|sink| sink.start(8, "older")), [0], "another turn");
        let ended = |sink: &SocketSink| {
            sink.start(9, "go");
            super::super::recording::end_turn(Some(sink), || Ok(()), Ok(ServerMsg::TurnDone));
        };
        assert_eq!(notices(ended), [0], "an ended turn");
        assert_eq!(notices(|sink| sink.start(9, "go")), [9]);
    }

    #[test]
    fn an_unbound_sink_reports_the_frame_was_not_sent() {
        let sink = SocketSink::default();
        assert!(!sink.send(&ServerMsg::Notice { text: "x".into() }));
    }

    #[test]
    fn a_bound_sink_reports_the_frame_was_sent() {
        let sink = SocketSink::default();
        let buffer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let writer: Writer = buffer.clone();
        sink.bind(1, writer);
        assert!(sink.send(&ServerMsg::Notice { text: "x".into() }));
        assert!(!buffer.lock().unwrap().is_empty());
    }

    #[test]
    fn an_alert_frame_carries_the_label() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        ralph_server::chat::memory::Store::new(main.clone())
            .append(ralph_core::chat_memory::Role::User, "main one")
            .unwrap();
        let id = ThreadId::parse("t4").unwrap();
        ensure(&main, &id).unwrap();
        let dir = thread_dir(&main, &id);
        let mut meta = ralph_server::chat::fork::read_meta(&dir).unwrap();
        meta.name = Some(ThreadLabel::parse("Auth work").unwrap());
        write_meta(&dir, &meta).unwrap();
        let clients = Arc::new(Clients::default());
        let buffer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let writer: Writer = buffer.clone();
        clients.greet(&writer, 1, &hello_reply(VERSION)).unwrap();
        let key = SessionKey::Thread(id);
        let emit = session_events(key, &dir, Arc::default(), clients);
        emit(Event::Blocked("w1 is blocked".into()));
        assert_eq!(frames(&buffer)[0].1["event"]["thread"], "Auth work");
    }

    #[test]
    fn fresh_reports_reach_the_sink_with_their_session_and_unread_count() {
        let key = SessionKey::Thread(ThreadId::parse("side").unwrap());
        let report = Report::from_worker(
            &ralph_core::worker::WorkerId::parse("w1").unwrap(),
            chrono::DateTime::UNIX_EPOCH,
            ralph_core::worker::ReportStatus::Done,
            "finished".into(),
        );
        let delivered = RefCell::new(Vec::new());
        let sink = inbox_sink(key, |msg| {
            delivered
                .borrow_mut()
                .push(serde_json::to_value(msg).unwrap())
        });
        sink(HostEvent::Repaint);
        sink(HostEvent::Fresh {
            fresh: vec![report.clone()],
            unread: 3,
        });
        assert_eq!(
            *delivered.borrow(),
            [serde_json::json!({
                "kind": "inbox", "thread": "side", "report": report, "unread": 3
            })]
        );
    }
}
