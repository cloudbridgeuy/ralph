use super::clients::{write_frame, Clients, Writer};
use ralph_core::chat_process::SessionKey;
use ralph_core::turn_event::{TurnEvent, TurnSink};
use ralph_server::chat::host::HostEvent;
use ralph_server::chat::serve_proto::{inbox_frame, turn_frame, ServerMsg};
use ralph_server::chat::session::{Emit, Event};
use std::sync::{Arc, Mutex};

#[derive(Debug, PartialEq, Eq)]
enum Audience {
    Bound,
    All,
}

fn event_route(key: &SessionKey, event: Event) -> (Audience, ServerMsg) {
    match event {
        Event::Notice(text) => (Audience::Bound, ServerMsg::Notice { text }),
        Event::Blocked(notice) => (
            Audience::All,
            ServerMsg::Alert {
                thread: match key {
                    SessionKey::Main => None,
                    SessionKey::Thread(name) => Some(name.to_string()),
                },
                notice,
            },
        ),
    }
}

pub(super) fn session_events(
    key: SessionKey,
    sink: Arc<SocketSink>,
    clients: Arc<Clients>,
) -> Emit {
    Arc::new(move |event| match event_route(&key, event) {
        (Audience::Bound, msg) => sink.send(&msg),
        (Audience::All, msg) => clients.push(&msg),
    })
}

pub(super) fn inbox_sink(key: SessionKey, deliver: impl Fn(ServerMsg)) -> impl Fn(HostEvent) {
    move |event| {
        if let HostEvent::Fresh { fresh, unread } = event {
            for report in fresh {
                deliver(inbox_frame(&key, report, unread));
            }
        }
    }
}

#[derive(Default)]
pub(super) struct SocketSink {
    bound: Mutex<Option<(u64, Writer)>>,
}

impl SocketSink {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<(u64, Writer)>> {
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

    fn send(&self, msg: &ServerMsg) {
        let bound = self.lock().clone();
        if let Some((id, writer)) = bound {
            let _ = write_frame(&writer, id, msg);
        }
    }
}

impl TurnSink for SocketSink {
    fn emit(&self, event: TurnEvent) {
        self.send(&turn_frame(event));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_thread::ThreadName;
    use ralph_core::worker::Report;
    use ralph_server::chat::serve_proto::{decode_frame, hello_reply, VERSION};
    use std::cell::RefCell;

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
        sink.bind(9, bound.1.clone());
        let side = SessionKey::Thread(ThreadName::parse("side").unwrap());
        let emit = session_events(side, Arc::clone(&sink), Arc::clone(&clients));
        emit(Event::Notice("run line".into()));
        emit(Event::Blocked("w1 is blocked".into()));
        let alert = serde_json::json!({
            "type": "alert", "thread": "side", "notice": "w1 is blocked"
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

    #[test]
    fn fresh_reports_reach_the_sink_with_their_session_and_unread_count() {
        let key = SessionKey::Thread(ThreadName::parse("side").unwrap());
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
                "type": "inbox", "thread": "side", "report": report, "unread": 3
            })]
        );
    }
}
