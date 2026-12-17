use super::RemoteSession;
use ralph_core::chat_thread::ThreadRef;
use ralph_core::serve_access::ConnectTarget;
use ralph_server::chat::serve_proto::{ClientMsg, HistoryOp, ServerMsg};
use reedline::{
    FileBackedHistory, History, HistoryItem, HistoryItemId, HistorySessionId, Result, SearchQuery,
};
use std::io;

type Flush = Box<dyn FnMut(Vec<String>) -> io::Result<()> + Send>;

pub(super) struct RemoteHistory {
    inner: FileBackedHistory,
    pending: Vec<String>,
    flush: Flush,
}

impl RemoteHistory {
    pub(super) fn loaded(lines: Vec<String>, flush: Flush) -> Self {
        let mut inner = FileBackedHistory::default();
        for line in lines {
            let _ = inner.save(HistoryItem::from_command_line(line));
        }
        Self {
            inner,
            pending: Vec::new(),
            flush,
        }
    }

    pub(super) fn for_socket(
        socket: ConnectTarget,
        thread: Option<ThreadRef>,
        lines: Vec<String>,
    ) -> Self {
        Self::loaded(
            lines,
            Box::new(move |batch| {
                let request = ClientMsg::History {
                    thread: thread.clone(),
                    op: HistoryOp::Append { lines: batch },
                };
                match RemoteSession::side(&socket, &request)? {
                    ServerMsg::History { .. } => Ok(()),
                    ServerMsg::Error { message } => Err(io::Error::other(message)),
                    _ => Err(io::Error::other(
                        "ralph serve did not answer the history request",
                    )),
                }
            }),
        )
    }
}

impl History for RemoteHistory {
    fn save(&mut self, item: HistoryItem) -> Result<HistoryItem> {
        let saved = self.inner.save(item)?;
        if saved.id.is_some() && !saved.command_line.is_empty() {
            self.pending.push(saved.command_line.clone());
        }
        Ok(saved)
    }

    fn load(&self, id: HistoryItemId) -> Result<HistoryItem> {
        self.inner.load(id)
    }

    fn count(&self, query: SearchQuery) -> Result<i64> {
        self.inner.count(query)
    }

    fn search(&self, query: SearchQuery) -> Result<Vec<HistoryItem>> {
        self.inner.search(query)
    }

    fn update(
        &mut self,
        id: HistoryItemId,
        updater: &dyn Fn(HistoryItem) -> HistoryItem,
    ) -> Result<()> {
        self.inner.update(id, updater)
    }

    fn clear(&mut self) -> Result<()> {
        self.pending.clear();
        self.inner.clear()
    }

    fn delete(&mut self, id: HistoryItemId) -> Result<()> {
        self.inner.delete(id)
    }

    fn sync(&mut self) -> io::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let batch = std::mem::take(&mut self.pending);
        if let Err(error) = (self.flush)(batch.clone()) {
            let mut restored = batch;
            restored.append(&mut self.pending);
            self.pending = restored;
            return Err(error);
        }
        Ok(())
    }

    fn session(&self) -> Option<HistorySessionId> {
        self.inner.session()
    }
}

impl Drop for RemoteHistory {
    fn drop(&mut self) {
        let _ = self.sync();
    }
}
