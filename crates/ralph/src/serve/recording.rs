use super::clients::{write_frame, Writer};
use super::sink::SocketSink;
use ralph_core::turn_log::{Page, TurnCursor, TurnLog};
use ralph_server::chat::serve_proto::{encode_frame, ServerMsg, WatchMode};
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};

pub(super) const CUT: &str = "earlier output of this turn was not kept";

pub(super) struct Recording {
    turn: u64,
    next: OnceLock<Arc<Recording>>,
    sent: String,
    log: Mutex<TurnLog<Arc<ServerMsg>>>,
    grown: Condvar,
    watchers: Mutex<Vec<(u64, Writer)>>,
}

struct Watcher<'a> {
    recording: &'a Recording,
    writer: &'a Writer,
}

impl Drop for Watcher<'_> {
    fn drop(&mut self) {
        self.recording
            .watchers()
            .retain(|(_, writer)| !Arc::ptr_eq(writer, self.writer));
    }
}

impl Recording {
    pub(super) fn new(request: u64, sent: &str) -> Self {
        Self {
            turn: RandomState::new().hash_one(request),
            next: OnceLock::new(),
            sent: sent.to_string(),
            log: Mutex::new(TurnLog::new(request)),
            grown: Condvar::new(),
            watchers: Mutex::new(Vec::new()),
        }
    }

    fn log(&self) -> MutexGuard<'_, TurnLog<Arc<ServerMsg>>> {
        self.log
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn watchers(&self) -> MutexGuard<'_, Vec<(u64, Writer)>> {
        self.watchers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn join<'a>(&'a self, id: u64, writer: &'a Writer) -> Watcher<'a> {
        self.watchers().push((id, Arc::clone(writer)));
        Watcher {
            recording: self,
            writer,
        }
    }

    pub(super) fn ask(&self, frame: &ServerMsg) -> bool {
        let watchers = self.watchers().clone();
        watchers
            .iter()
            .filter(|(id, writer)| write_frame(writer, *id, frame).is_ok())
            .count()
            > 0
    }

    pub(super) fn runs(&self, request: u64) -> bool {
        self.log().runs(request)
    }

    pub(super) fn plays_for(&self, wanted: Option<u64>) -> bool {
        self.log().plays_for(wanted)
    }

    pub(super) fn push(&self, frame: ServerMsg, delivered: bool) {
        let bytes = encode_frame(0, &frame).len();
        self.log().push(bytes, Arc::new(frame), delivered);
        self.grown.notify_all();
    }

    pub(super) fn turn(&self) -> u64 {
        self.turn
    }

    pub(super) fn next(&self) -> Option<Arc<Recording>> {
        self.next.get().cloned()
    }

    pub(super) fn chain(&self, next: &Arc<Recording>) {
        let _ = self.next.set(Arc::clone(next));
    }

    pub(super) fn sent(&self) -> &str {
        &self.sent
    }

    pub(super) fn page(&self, cursor: usize) -> Page<Arc<ServerMsg>> {
        self.log().page(cursor)
    }

    pub(super) fn finish(&self, end: ServerMsg) {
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

    fn play(
        &self,
        from: TurnCursor,
        id: u64,
        writer: &Writer,
        held: impl FnOnce() -> Vec<ServerMsg>,
    ) -> io::Result<ServerMsg> {
        let _watcher = self.join(id, writer);
        let sent = self.sent.clone();
        write_frame(writer, id, &ServerMsg::Watching { sent, turn: None })?;
        let mut page = self.log().page(from.0);
        let mut held = Some(held);
        loop {
            if page.cut {
                let text = CUT.to_string();
                write_frame(writer, 0, &ServerMsg::Notice { text })?;
            }
            for frame in &page.frames {
                write_frame(writer, id, frame)?;
            }
            for ask in held.take().map(|held| held()).unwrap_or_default() {
                write_frame(writer, id, &ask)?;
            }
            if let Some(end) = page.end {
                self.log().mark_played();
                return Ok(ServerMsg::clone(&end));
            }
            page = self.next_page(page.next);
        }
    }
}

pub(super) fn watch(
    sink: &SocketSink,
    mode: WatchMode,
    id: u64,
    writer: &Writer,
    held: impl FnOnce() -> Vec<ServerMsg>,
) -> io::Result<ServerMsg> {
    let (wanted, from) = match mode {
        WatchMode::Observe => (None, TurnCursor::default()),
        WatchMode::Rebind { request, from } => (Some(request), from),
    };
    match sink.playing(wanted) {
        Some(recording) => recording.play(from, id, writer, held),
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
