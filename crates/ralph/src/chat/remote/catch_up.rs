use super::idle::lock;
use super::{read_push, show, RemoteSession};
use ralph_server::chat::serve_proto::{catch_up, ClientMsg, ServerMsg};
use std::error::Error;

impl RemoteSession {
    pub(super) fn missed(
        &self,
        stop: impl Fn() -> bool,
    ) -> Result<Option<Vec<ServerMsg>>, Box<dyn Error>> {
        let Some(reply) = self.ask_until(&ClientMsg::Standing, stop)? else {
            return Ok(None);
        };
        match reply {
            ServerMsg::Standing(standing) => {
                Ok(Some(catch_up(lock(&self.stream).heard(), &standing)))
            }
            ServerMsg::Error { message } => {
                let text = format!("Could not list missed blocks: {message}");
                Ok(Some(vec![ServerMsg::Notice { text }]))
            }
            _ => Err("ralph serve did not answer the standing request".into()),
        }
    }

    pub(super) fn first_catch_up(&self, stop: impl Fn() -> bool) -> Vec<ServerMsg> {
        match self.missed(stop) {
            Ok(missed) => missed.unwrap_or_default(),
            Err(error) => vec![ServerMsg::Notice {
                text: format!("Could not list missed blocks: {error}"),
            }],
        }
    }

    pub(super) fn report(&self, missed: &[ServerMsg]) {
        for msg in missed {
            lock(&self.stream).hear(msg);
            if let Some(push) = read_push(msg) {
                show(&self.alert, push);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::pair_session;
    use super::*;
    use ralph_core::chat_answer::CHAT_TARGET;
    use ralph_core::worker::{BlockedContent, PermissionOption, WorkerId};
    use ralph_server::chat::serve_proto::{
        decode_frame, encode_frame, BlockedMap, Covered, Standing, StandingAsk, StandingBlock,
    };
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    const BIGGER_THAN_ANY_SOCKET_BUFFER: usize = 300 * 1024;

    fn ask(request_id: &str, summary: &str) -> BlockedContent {
        BlockedContent {
            request_id: request_id.into(),
            tool: "Bash".into(),
            summary: summary.into(),
            options: vec![PermissionOption {
                option_id: "allow_once".into(),
                name: "Allow once".into(),
                kind: "allow_once".into(),
            }],
            pending: Vec::new(),
        }
    }

    fn main_covered() -> Vec<Covered> {
        vec![Covered {
            thread: None,
            label: None,
        }]
    }

    fn worker_block(content: BlockedContent) -> StandingBlock {
        StandingBlock {
            thread: None,
            worker: WorkerId::parse("w1").unwrap(),
            content,
        }
    }

    fn blocked(worker: &str, content: BlockedContent) -> ServerMsg {
        ServerMsg::Blocked {
            thread: None,
            label: None,
            worker: worker.into(),
            content: Some(content),
        }
    }

    fn fake_serve(server: UnixStream, reply: Option<ServerMsg>) -> JoinHandle<Vec<ClientMsg>> {
        thread::spawn(move || {
            let Ok(()) = server.set_read_timeout(Some(Duration::from_secs(2))) else {
                return Vec::new();
            };
            let mut writer = &server;
            let mut line = String::new();
            let Ok(1..) = BufReader::new(&server).read_line(&mut line) else {
                return Vec::new();
            };
            let Ok(frame) = decode_frame::<ClientMsg>(line.trim_end()) else {
                return Vec::new();
            };
            if let Some(reply) = reply {
                let _ = writer.write_all(encode_frame(frame.id, &reply).as_bytes());
            }
            vec![frame.body]
        })
    }

    fn lines(frames: &[ServerMsg]) -> Vec<String> {
        frames.iter().map(|msg| encode_frame(0, msg)).collect()
    }

    fn within_five_seconds() -> impl Fn() -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        move || Instant::now() > deadline
    }

    fn caught_up(standing: Standing) -> (Vec<ServerMsg>, Vec<ClientMsg>) {
        let (session, server) = pair_session(Duration::from_millis(20));
        let serve = fake_serve(server, Some(ServerMsg::Standing(standing)));
        let shown = session.first_catch_up(within_five_seconds());
        (shown, serve.join().unwrap())
    }

    #[test]
    fn a_fresh_client_reports_a_worker_block_raised_before_it_attached() {
        let (shown, asked) = caught_up(Standing {
            covered: main_covered(),
            blocked: vec![worker_block(ask("r1", "ls"))],
            asks: Vec::new(),
        });
        assert_eq!(lines(&shown), lines(&[blocked("w1", ask("r1", "ls"))]));
        assert_eq!(asked, vec![ClientMsg::Standing]);
    }

    #[test]
    fn a_fresh_client_does_not_repeat_a_held_ask_it_already_heard() {
        let (session, server) = pair_session(Duration::from_millis(20));
        lock(&session.stream).hear(&blocked(CHAT_TARGET, ask("a1", "rm")));
        let serve = fake_serve(
            server,
            Some(ServerMsg::Standing(Standing {
                covered: main_covered(),
                blocked: vec![worker_block(ask("r1", "ls"))],
                asks: vec![StandingAsk {
                    thread: None,
                    content: ask("a1", "rm"),
                }],
            })),
        );
        let shown = session.first_catch_up(within_five_seconds());
        assert_eq!(lines(&shown), lines(&[blocked("w1", ask("r1", "ls"))]));
        assert_eq!(serve.join().unwrap(), vec![ClientMsg::Standing]);
    }

    #[test]
    fn a_fresh_client_reads_a_standing_reply_larger_than_a_socket_buffer() {
        let huge = "x".repeat(BIGGER_THAN_ANY_SOCKET_BUFFER);
        let (shown, asked) = caught_up(Standing {
            covered: main_covered(),
            blocked: vec![worker_block(ask("r1", &huge))],
            asks: Vec::new(),
        });
        assert_eq!(lines(&shown), lines(&[blocked("w1", ask("r1", &huge))]));
        assert_eq!(asked, vec![ClientMsg::Standing]);
    }

    #[test]
    fn a_fresh_client_shows_a_notice_when_serve_closes_before_standing() {
        let (session, server) = pair_session(Duration::from_millis(20));
        drop(server);
        let shown = session.first_catch_up(within_five_seconds());
        let notices: Vec<&str> = shown
            .iter()
            .filter_map(|msg| match msg {
                ServerMsg::Notice { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(notices.len(), 1, "shown: {:?}", lines(&shown));
        assert!(notices[0].starts_with("Could not list missed blocks:"));
    }

    #[test]
    fn a_fresh_client_with_nothing_open_reports_nothing() {
        let (shown, _asked) = caught_up(Standing {
            covered: main_covered(),
            ..Standing::default()
        });
        assert_eq!(lines(&shown), Vec::<String>::new());
    }

    #[test]
    fn a_block_reported_on_first_attach_is_heard() {
        let (session, server) = pair_session(Duration::from_millis(20));
        let serve = fake_serve(
            server,
            Some(ServerMsg::Standing(Standing {
                covered: main_covered(),
                blocked: vec![worker_block(ask("r1", "ls"))],
                asks: Vec::new(),
            })),
        );
        session.report(&session.first_catch_up(within_five_seconds()));
        let expected = BlockedMap::from([((None, "w1".to_string()), ask("r1", "ls"))]);
        assert_eq!(lock(&session.stream).heard(), &expected);
        assert_eq!(serve.join().unwrap(), vec![ClientMsg::Standing]);
    }
}
