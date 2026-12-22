use super::clients::Writer;
use super::connection::slot;
use super::open::OpenSession;
use super::Host;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_socket::MAX_FRAME_BYTES;
#[cfg(test)]
use ralph_core::serve_event_log::LIVENESS_TIMEOUT;
use ralph_core::serve_log::{ClientEvent, ClientNo, QuestionKind, Scope, ServeEvent};
use ralph_core::serve_supervisor::Effect;
use ralph_server::chat::ask::Ask;
use ralph_server::chat::serve_proto::{
    decode_frame, encode_frame, AskKind, AskReply, ClientMsg, EditOutcome, Envelope, ServerMsg,
};
use ralph_server::chat::serve_stream::ServeStream;
use ralph_server::chat::turn::TurnOutcome;
use std::error::Error;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(200);

pub(super) trait WireReader: BufRead {
    fn stream(&self) -> &ServeStream;
    fn trace(&self) -> Option<(super::ServeLog, u64)> {
        None
    }
}

impl WireReader for BufReader<ServeStream> {
    fn stream(&self) -> &ServeStream {
        self.get_ref()
    }
}

pub(super) struct TracedReader {
    pub reader: BufReader<ServeStream>,
    pub log: super::ServeLog,
    pub number: u64,
}

impl Read for TracedReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.read(buf)
    }
}

impl BufRead for TracedReader {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.reader.fill_buf()
    }
    fn consume(&mut self, amount: usize) {
        self.reader.consume(amount);
    }
}

impl WireReader for TracedReader {
    fn stream(&self) -> &ServeStream {
        self.reader.get_ref()
    }
    fn trace(&self) -> Option<(super::ServeLog, u64)> {
        Some((self.log, self.number))
    }
}

pub(super) struct Wire<'a> {
    pub id: u64,
    pub reader: &'a mut dyn WireReader,
    pub writer: &'a Writer,
    pub timeout: Duration,
}

pub(super) struct SharedWriter(pub(super) Writer);

impl Write for SharedWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.locked().write(buf)
    }

    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        self.locked().write_all(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.locked().flush()
    }
}

impl SharedWriter {
    fn locked(&self) -> std::sync::MutexGuard<'_, dyn Write + Send + 'static> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

pub(super) struct WireAsk<R, W> {
    reader: R,
    writer: W,
    id: u64,
    cancel: CancelToken,
    lost: bool,
    pending: Vec<u8>,
    last_rx: Instant,
    liveness_timeout: Duration,
    observed: Option<(super::ServeLog, u64)>,
}

impl<R: BufRead, W: Write> WireAsk<R, W> {
    #[cfg(test)]
    pub(super) fn new(reader: R, writer: W, id: u64, cancel: CancelToken) -> Self {
        Self::with_timeout(reader, writer, id, cancel, LIVENESS_TIMEOUT)
    }

    pub(super) fn with_timeout(
        reader: R,
        writer: W,
        id: u64,
        cancel: CancelToken,
        liveness_timeout: Duration,
    ) -> Self {
        Self {
            reader,
            writer,
            id,
            cancel,
            lost: false,
            pending: Vec::new(),
            last_rx: Instant::now(),
            liveness_timeout,
            observed: None,
        }
    }

    fn send(&mut self, id: u64, msg: &ServerMsg) -> bool {
        self.writer
            .write_all(encode_frame(id, msg).as_bytes())
            .is_ok()
    }

    fn line(&mut self) -> Option<String> {
        loop {
            if self.cancel.is_cancelled() || self.pending.len() > MAX_FRAME_BYTES {
                return None;
            }
            let room = (MAX_FRAME_BYTES + 1 - self.pending.len()) as u64;
            match (&mut self.reader)
                .take(room)
                .read_until(b'\n', &mut self.pending)
            {
                Ok(0) => return None,
                Ok(_) if self.pending.ends_with(b"\n") => {
                    self.last_rx = Instant::now();
                    let line = std::mem::take(&mut self.pending);
                    return Some(String::from_utf8_lossy(&line).into_owned());
                }
                Ok(_) => {
                    self.last_rx = Instant::now();
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    if self.last_rx.elapsed() >= self.liveness_timeout {
                        return None;
                    }
                }
                Err(_) => return None,
            }
        }
    }
}

impl<R: BufRead, W: Write> WireAsk<R, W> {
    fn exchange(&mut self, asked: AskKind) -> Option<AskReply> {
        self.last_rx = Instant::now();
        let kind = match &asked {
            AskKind::Line { .. } => QuestionKind::Line,
            AskKind::Edit { .. } => QuestionKind::Edit,
        };
        if !self.send(self.id, &ServerMsg::Ask { ask: asked }) {
            self.lost = true;
            return None;
        }
        if let Some((log, number)) = self.observed {
            log.emit(
                Scope::Client(ClientNo(number)),
                ServeEvent::Client(ClientEvent::Question(kind)),
            );
        }
        loop {
            let Some(line) = self.line() else {
                self.lost = true;
                return None;
            };
            let frame = decode_frame::<ClientMsg>(line.trim_end());
            super::log::observe_frame(self.observed, &frame);
            let (id, reply) = match frame {
                Ok(Envelope {
                    body: ClientMsg::Reply { answer },
                    ..
                }) => {
                    if let Some((log, number)) = self.observed {
                        log.emit(
                            Scope::Client(ClientNo(number)),
                            ServeEvent::Client(ClientEvent::Answer(kind)),
                        );
                    }
                    return Some(answer);
                }
                Ok(Envelope {
                    id,
                    body: ClientMsg::Ping { token },
                    ..
                }) => (id, ServerMsg::Pong { token }),
                Ok(Envelope { id, .. }) => (
                    id,
                    ServerMsg::Error {
                        message: "a question is open".to_string(),
                    },
                ),
                Err(error) => (
                    0,
                    ServerMsg::Error {
                        message: error.to_string(),
                    },
                ),
            };
            if !self.send(id, &reply) {
                self.lost = true;
                return None;
            }
        }
    }
}

impl<R: BufRead, W: Write> Ask for WireAsk<R, W> {
    fn answer(&mut self, prompt: &str) -> Option<String> {
        match self.exchange(AskKind::Line {
            prompt: prompt.to_string(),
        }) {
            Some(AskReply::Line(answer)) => answer,
            _ => None,
        }
    }

    fn edit(&mut self, path: &Path) -> io::Result<()> {
        let original = std::fs::read_to_string(path)?;
        if original.len() > MAX_FRAME_BYTES / 2 {
            return Err(io::Error::other(format!(
                "{} is too large to edit over the socket",
                path.display()
            )));
        }
        let name = path
            .file_name()
            .and_then(|part| part.to_str())
            .unwrap_or("plan.toml")
            .to_string();
        match self.exchange(AskKind::Edit {
            name,
            content: original,
        }) {
            Some(AskReply::Edited(EditOutcome::Saved { content })) => atomic_write(path, &content),
            Some(AskReply::Edited(EditOutcome::Unchanged)) => Ok(()),
            Some(AskReply::Edited(EditOutcome::Failed { reason })) => Err(io::Error::other(reason)),
            Some(AskReply::Line(_)) => Err(io::Error::other("the client did not open the editor")),
            None => Err(io::Error::other("the client went away")),
        }
    }

    fn lost(&self) -> bool {
        self.lost
    }
}

fn atomic_write(path: &Path, content: &str) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(content.as_bytes())?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|err| err.error)?;
    Ok(())
}

pub(super) fn asks_after(outcome: &Result<TurnOutcome, Box<dyn Error>>) -> bool {
    matches!(outcome, Ok(ended) if *ended != TurnOutcome::Exit)
}

pub(super) fn asking<T>(
    open: &OpenSession,
    wire: &mut Wire,
    run: impl FnOnce(&mut dyn Ask) -> T,
) -> Option<T> {
    let poll = POLL.min(wire.timeout);
    wire.reader.stream().set_read_timeout(Some(poll)).ok()?;
    let observed = wire.reader.trace();
    let mut ask = WireAsk::with_timeout(
        &mut *wire.reader,
        SharedWriter(Arc::clone(wire.writer)),
        wire.id,
        open.begin_ask(),
        wire.timeout,
    );
    ask.observed = observed;
    let ran = run(&mut ask);
    let _ = wire.reader.stream().set_read_timeout(None);
    Some(ran)
}

pub(super) fn ask_proposed(open: &OpenSession, wire: &mut Wire) -> bool {
    asking(open, wire, |ask| open.approve_proposed(ask)).unwrap_or(false)
}

pub(super) fn ask_rebound(
    host: &Host,
    key: &SessionKey,
    end: ServerMsg,
    wire: &mut Wire,
) -> (ServerMsg, Vec<Effect>) {
    let replied = matches!(end, ServerMsg::TurnDone | ServerMsg::Screen(_));
    let proposed = || {
        host.sessions
            .get(key)
            .is_some_and(|open| open.has_proposed())
    };
    if !replied || !proposed() {
        return (end, Vec::new());
    }
    let (_, after) = slot(host, key, |key| {
        if let Some(open) = host.sessions.get(key) {
            open.sink.bind(wire.id, Arc::clone(wire.writer));
            ask_proposed(&open, wire);
            open.sink.unbind();
        }
        Ok(end.clone())
    });
    (end, after)
}

pub(super) fn send(
    host: &Host,
    key: &SessionKey,
    text: &str,
    wire: &mut Wire,
) -> (ServerMsg, Vec<Effect>) {
    let claimed = std::cell::Cell::new(false);
    let result = slot(host, key, |key| {
        claimed.set(true);
        super::connection::run_turn(host, key, text, wire, super::log::PromptKind::Typed)
    });
    if !claimed.get() {
        if let Some((log, number)) = wire.reader.trace() {
            log.emit(Scope::Client(ClientNo(number)), ServeEvent::TurnRejected);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use ralph_core::schedule::{Task, TaskKind, TaskStatus};
    use ralph_server::chat::schedule::approve_proposed;
    use ralph_server::chat::serve_proto::decode_frame;
    use ralph_server::chat::session::Emit;
    use ralph_server::schedule_store::ScheduleStore;
    use std::collections::VecDeque;
    use std::io::Read;
    use std::sync::Arc;
    use std::time::Duration;

    struct Steps(VecDeque<Option<Vec<u8>>>);

    impl Read for Steps {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.0.pop_front() {
                None => Ok(0),
                Some(None) => Err(io::ErrorKind::WouldBlock.into()),
                Some(Some(bytes)) => {
                    buf[..bytes.len()].copy_from_slice(&bytes);
                    Ok(bytes.len())
                }
            }
        }
    }

    fn reader(steps: Vec<Option<Vec<u8>>>) -> BufReader<Steps> {
        BufReader::new(Steps(steps.into()))
    }

    fn reply(id: u64, line: Option<&str>) -> Vec<u8> {
        encode_frame(
            id,
            &ClientMsg::Reply {
                answer: AskReply::Line(line.map(str::to_string)),
            },
        )
        .into_bytes()
    }

    fn propose(store: &ScheduleStore, id: &str) {
        store
            .save(&Task {
                id: id.to_string(),
                kind: TaskKind::Command {
                    command: format!("echo {id}"),
                },
                follow_up: None,
                at: Utc::now() + chrono::Duration::minutes(30),
                timeout_secs: None,
                status: TaskStatus::Proposed,
                late: false,
                started: None,
                deadline: None,
                repeat: None,
            })
            .unwrap();
    }

    #[test]
    fn a_plain_turn_asks_about_each_proposed_task() {
        let dir = tempfile::tempdir().unwrap();
        let store = ScheduleStore::new(dir.path().to_path_buf());
        propose(&store, "a");
        propose(&store, "b");
        let mut written = Vec::new();
        let input = [reply(7, Some("y")), reply(7, Some("n"))].concat();
        let mut ask = WireAsk::new(
            reader(vec![Some(input)]),
            &mut written,
            7,
            CancelToken::default(),
        );
        let emit: Emit = Arc::new(|_| {});
        assert!(approve_proposed(
            &store,
            Duration::from_secs(60),
            &mut ask,
            &emit
        ));
        let asked: Vec<_> = std::str::from_utf8(&written)
            .unwrap()
            .lines()
            .map(|line| decode_frame::<ServerMsg>(line).unwrap())
            .collect();
        assert_eq!(asked.len(), 2);
        assert!(asked.iter().all(|frame| frame.id == 7));
        assert!(asked
            .iter()
            .all(|frame| matches!(frame.body, ServerMsg::Ask { .. })));
        let left = store.load_all();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].status, TaskStatus::Pending);
        assert!(asks_after(&Ok(TurnOutcome::Replied)));
        assert!(asks_after(&Ok(TurnOutcome::Unanswered)));
        assert!(!asks_after(&Ok(TurnOutcome::Exit)));
        assert!(!asks_after(&Err("down".into())));
    }

    #[test]
    fn a_closed_connection_answers_none_and_marks_the_ask_lost() {
        let mut written = Vec::new();
        let mut ask = WireAsk::new(reader(vec![]), &mut written, 1, CancelToken::default());
        assert!(!ask.lost());
        assert_eq!(ask.answer("go? "), None);
        assert!(ask.lost());
    }

    #[test]
    fn a_reply_without_a_newline_is_cut_at_the_frame_limit() {
        let flood = vec![Some(vec![b'x'; 4096]); MAX_FRAME_BYTES * 3 / 4096];
        let mut ask = WireAsk::new(reader(flood), Vec::new(), 1, CancelToken::default());
        assert_eq!(ask.answer("go? "), None);
        assert!(ask.lost());
        assert!(ask.pending.len() <= MAX_FRAME_BYTES + 1);
    }

    #[test]
    fn a_cancelled_ask_answers_none_and_is_lost() {
        let cancel = CancelToken::default();
        cancel.cancel();
        let mut ask = WireAsk::new(reader(vec![None]), Vec::new(), 1, cancel);
        assert_eq!(ask.answer("go? "), None);
        assert!(ask.lost());
    }

    #[test]
    fn a_partial_reply_line_survives_a_read_timeout() {
        let whole = reply(3, Some("y"));
        let (head, tail) = whole.split_at(whole.len() / 2);
        let mut ask = WireAsk::new(
            reader(vec![Some(head.to_vec()), None, Some(tail.to_vec())]),
            Vec::new(),
            3,
            CancelToken::default(),
        );
        assert_eq!(ask.answer("go? "), Some("y".to_string()));
        assert!(!ask.lost());
    }

    #[test]
    fn another_frame_while_asking_gets_an_error_and_the_wait_continues() {
        let status = encode_frame(9, &ClientMsg::Status { thread: None }).into_bytes();
        let input = [status, reply(3, None)].concat();
        let mut written = Vec::new();
        let mut ask = WireAsk::new(
            reader(vec![Some(input)]),
            &mut written,
            3,
            CancelToken::default(),
        );
        assert_eq!(ask.answer("go? "), None);
        assert!(!ask.lost());
        let frames: Vec<_> = std::str::from_utf8(&written)
            .unwrap()
            .lines()
            .map(|line| decode_frame::<ServerMsg>(line).unwrap())
            .collect();
        assert_eq!(frames[1].id, 9);
        assert!(matches!(frames[1].body, ServerMsg::Error { .. }));
    }

    #[test]
    fn an_edit_question_returns_the_client_editor_result() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("run.toml");
        std::fs::write(&file, "name = \"before\"\n").unwrap();
        let edited = |result: EditOutcome| {
            let input = encode_frame(
                5,
                &ClientMsg::Reply {
                    answer: AskReply::Edited(result),
                },
            )
            .into_bytes();
            let mut written = Vec::new();
            let mut ask = WireAsk::new(
                reader(vec![Some(input)]),
                &mut written,
                5,
                CancelToken::default(),
            );
            let outcome = ask.edit(&file);
            let lost = ask.lost();
            let asked =
                decode_frame::<ServerMsg>(std::str::from_utf8(&written).unwrap().trim_end())
                    .unwrap();
            assert_eq!(asked.id, 5);
            assert!(matches!(
                asked.body,
                ServerMsg::Ask {
                    ask: AskKind::Edit { name, content }
                } if name == "run.toml" && content == "name = \"before\"\n"
            ));
            (outcome, lost)
        };
        let (unchanged, lost) = edited(EditOutcome::Unchanged);
        assert!(unchanged.is_ok() && !lost);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "name = \"before\"\n"
        );

        let (failed, _) = edited(EditOutcome::Failed {
            reason: "editor exited".into(),
        });
        assert_eq!(failed.unwrap_err().to_string(), "editor exited");

        let (saved, lost) = edited(EditOutcome::Saved {
            content: "name = \"after\"\n".into(),
        });
        assert!(saved.is_ok() && !lost);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "name = \"after\"\n"
        );

        let mut gone = WireAsk::new(reader(vec![]), Vec::new(), 5, CancelToken::default());
        assert!(gone.edit(&file).is_err());
        assert!(gone.lost());
    }
}
