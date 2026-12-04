use ralph_server::chat::serve_proto::{encode_frame, ServerMsg};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub(super) type Writer = Arc<Mutex<dyn Write + Send>>;

pub(super) fn client_writer(stream: UnixStream) -> Writer {
    Arc::new(Mutex::new(stream))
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
}

#[derive(Default)]
pub(super) struct Clients {
    attached: Mutex<Vec<Client>>,
    next: AtomicU64,
}

impl Clients {
    fn attached(&self) -> std::sync::MutexGuard<'_, Vec<Client>> {
        self.attached
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(super) fn greet(
        &self,
        writer: &Writer,
        id: u64,
        hello: &ServerMsg,
    ) -> std::io::Result<u64> {
        let mut stream = writer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let client = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        self.attached().push(Client {
            id: client,
            writer: Arc::clone(writer),
        });
        if let Err(error) = stream.write_all(encode_frame(id, hello).as_bytes()) {
            self.detach(client);
            return Err(error);
        }
        Ok(client)
    }

    pub(super) fn detach(&self, client: u64) {
        self.attached().retain(|peer| peer.id != client);
    }

    pub(super) fn push(&self, msg: &ServerMsg) {
        let recipients = self.attached().clone();
        let frame = encode_frame(0, msg);
        for peer in recipients {
            let mut stream = peer
                .writer
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if stream.write_all(frame.as_bytes()).is_err() {
                self.detach(peer.id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_process::SessionKey;
    use ralph_core::worker::Report;
    use ralph_server::chat::serve_proto::{decode_frame, hello_reply, inbox_frame, VERSION};
    use std::io::{BufRead, BufReader, ErrorKind, Read};
    use std::time::Duration;

    const GIVE_UP: Duration = Duration::from_millis(20);

    fn deaf_pair() -> (Writer, UnixStream, UnixStream) {
        let (server, peer) = UnixStream::pair().unwrap();
        server.set_write_timeout(Some(GIVE_UP)).unwrap();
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
        clients.push(&inbox_frame(&SessionKey::Main, report, 1));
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
                ServerMsg::Inbox {
                    thread: None,
                    unread: 1,
                    ..
                }
            ));
        }
    }
}
