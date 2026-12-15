use super::idle::lock;
use super::{read_caught_up, read_push, show, RemoteSession};
use ralph_server::chat::serve_proto::{catch_up, CaughtUp, ClientMsg, ServerMsg};
use std::error::Error;

pub(super) enum Missed {
    Frame(ServerMsg),
    CaughtUp(CaughtUp),
}

impl RemoteSession {
    pub(super) fn missed(
        &self,
        stop: impl Fn() -> bool,
    ) -> Result<Option<Vec<Missed>>, Box<dyn Error>> {
        let Some(reply) = self.ask_until(&ClientMsg::Standing, stop)? else {
            return Ok(None);
        };
        match reply {
            ServerMsg::Standing(standing) => Ok(Some(
                catch_up(lock(&self.stream).heard(), &standing)
                    .into_iter()
                    .map(Missed::CaughtUp)
                    .collect(),
            )),
            ServerMsg::Error { message } => {
                let text = format!("Could not list missed blocks: {message}");
                Ok(Some(vec![Missed::Frame(ServerMsg::Notice { text })]))
            }
            _ => Err("ralph serve did not answer the standing request".into()),
        }
    }

    pub(super) fn first_catch_up(&self, stop: impl Fn() -> bool) -> Vec<Missed> {
        match self.missed(stop) {
            Ok(missed) => missed.unwrap_or_default(),
            Err(error) => vec![Missed::Frame(ServerMsg::Notice {
                text: format!("Could not list missed blocks: {error}"),
            })],
        }
    }

    pub(super) fn report(&self, missed: &[Missed]) {
        for item in missed {
            match item {
                Missed::Frame(msg) => {
                    lock(&self.stream).hear(msg);
                    if let Some(push) = read_push(msg) {
                        show(&self.alert, push);
                    }
                }
                Missed::CaughtUp(caught) => {
                    lock(&self.stream).hear_caught_up(caught);
                    show(&self.alert, read_caught_up(caught));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{pair_session, BIGGER_THAN_ANY_SOCKET_BUFFER};
    use super::*;
    use ralph_core::chat_answer::AnswerTarget;
    use ralph_core::worker::{BlockedContent, PermissionOption, WorkerId};
    use ralph_server::chat::serve_proto::{
        decode_frame, encode_frame, Covered, HeardBlockedMap, Standing, StandingAsk, StandingBlock,
    };
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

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

    fn caught_blocked(worker: &str, content: BlockedContent) -> Missed {
        Missed::CaughtUp(CaughtUp::Blocked {
            thread: None,
            label: None,
            worker: WorkerId::parse(worker).unwrap(),
            content: Some(content),
        })
    }

    fn chat_ask(content: BlockedContent) -> ServerMsg {
        ServerMsg::ChatAsk {
            thread: None,
            label: None,
            content,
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

    fn lines(items: &[Missed]) -> Vec<String> {
        items
            .iter()
            .filter_map(|item| match item {
                Missed::Frame(msg) => read_push(msg).map(|p| p.line),
                Missed::CaughtUp(caught) => Some(read_caught_up(caught).line),
            })
            .collect()
    }

    fn within_five_seconds() -> impl Fn() -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        move || Instant::now() > deadline
    }

    fn caught_up(standing: Standing) -> (Vec<Missed>, Vec<ClientMsg>) {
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
        assert_eq!(
            lines(&shown),
            lines(&[caught_blocked("w1", ask("r1", "ls"))])
        );
        assert_eq!(asked, vec![ClientMsg::Standing]);
    }

    #[test]
    fn a_fresh_client_does_not_repeat_a_held_ask_it_already_heard() {
        let (session, server) = pair_session(Duration::from_millis(20));
        lock(&session.stream).hear(&chat_ask(ask("a1", "rm")));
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
        assert_eq!(
            lines(&shown),
            lines(&[caught_blocked("w1", ask("r1", "ls"))])
        );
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
        assert_eq!(
            lines(&shown),
            lines(&[caught_blocked("w1", ask("r1", &huge))])
        );
        assert_eq!(asked, vec![ClientMsg::Standing]);
    }

    #[test]
    fn a_fresh_client_shows_a_notice_when_serve_closes_before_standing() {
        let (session, server) = pair_session(Duration::from_millis(20));
        drop(server);
        let shown = session.first_catch_up(within_five_seconds());
        let notices: Vec<&str> = shown
            .iter()
            .filter_map(|item| match item {
                Missed::Frame(ServerMsg::Notice { text }) => Some(text.as_str()),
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
        let expected = HeardBlockedMap::from([(
            (None, AnswerTarget::Worker(WorkerId::parse("w1").unwrap())),
            ask("r1", "ls"),
        )]);
        assert_eq!(lock(&session.stream).heard(), &expected);
        assert_eq!(serve.join().unwrap(), vec![ClientMsg::Standing]);
    }
}
