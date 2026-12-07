use super::clients::{write_frame, Writer};
use super::sink::SocketSink;
use ralph_core::turn_log::{Page, TurnLog};
use ralph_server::chat::serve_proto::{encode_frame, ServerMsg};
use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

const CUT: &str = "earlier output of this turn was not kept";

pub(super) struct Recording {
    sent: String,
    log: Mutex<TurnLog<Arc<ServerMsg>>>,
    grown: Condvar,
}

impl Recording {
    pub(super) fn new(request: u64, sent: &str) -> Self {
        Self {
            sent: sent.to_string(),
            log: Mutex::new(TurnLog::new(request)),
            grown: Condvar::new(),
        }
    }

    fn log(&self) -> MutexGuard<'_, TurnLog<Arc<ServerMsg>>> {
        self.log
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(super) fn plays_for(&self, wanted: Option<u64>) -> bool {
        self.log().plays_for(wanted)
    }

    pub(super) fn push(&self, frame: ServerMsg, delivered: bool) {
        let bytes = encode_frame(0, &frame).len();
        self.log().push(bytes, Arc::new(frame), delivered);
        self.grown.notify_all();
    }

    fn finish(&self, end: ServerMsg) {
        self.log().finish(Arc::new(end));
        self.grown.notify_all();
    }

    fn next_page(&self, cursor: usize) -> Page<Arc<ServerMsg>> {
        let waiting = |log: &mut TurnLog<Arc<ServerMsg>>| {
            let page = log.page(cursor);
            page.frames.is_empty() && page.end.is_none()
        };
        self.grown
            .wait_while(self.log(), waiting)
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .page(cursor)
    }

    fn play(&self, id: u64, writer: &Writer) -> io::Result<ServerMsg> {
        let sent = self.sent.clone();
        write_frame(writer, id, &ServerMsg::Watching { sent })?;
        let mut cursor = 0;
        loop {
            let page = self.next_page(cursor);
            if page.cut {
                let text = CUT.to_string();
                write_frame(writer, id, &ServerMsg::Notice { text })?;
            }
            for frame in &page.frames {
                write_frame(writer, id, frame)?;
            }
            if let Some(end) = page.end {
                self.log().mark_played();
                return Ok(ServerMsg::clone(&end));
            }
            cursor = page.next;
        }
    }
}

pub(super) fn watch(
    sink: &SocketSink,
    wanted: Option<u64>,
    id: u64,
    writer: &Writer,
    _held: impl FnOnce() -> Vec<ServerMsg>,
) -> io::Result<ServerMsg> {
    match sink.playing(wanted) {
        Some(recording) => recording.play(id, writer),
        None => Ok(ServerMsg::Done {
            message: String::new(),
        }),
    }
}

pub(super) fn end_turn(
    sink: Option<&SocketSink>,
    free: impl FnOnce() -> Result<(), String>,
    outcome: Result<ServerMsg, String>,
) -> ServerMsg {
    let recording = sink.and_then(SocketSink::recording);
    let reply = free()
        .and(outcome)
        .unwrap_or_else(|message| ServerMsg::Error { message });
    if let Some(recording) = recording {
        recording.finish(reply.clone());
    }
    reply
}

#[cfg(test)]
mod tests;
