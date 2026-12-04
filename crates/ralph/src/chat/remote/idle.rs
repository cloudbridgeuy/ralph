#![cfg_attr(
    not(test),
    expect(dead_code, reason = "no caller until the idle callback")
)]

use super::{Loss, Push};
use ralph_server::chat::serve_proto::{decode_frame, ServerMsg};
use std::error::Error;
use std::io::{self, BufRead, BufReader};
use std::os::unix::net::UnixStream;

pub(super) struct Wire {
    pub(super) reader: BufReader<UnixStream>,
    pub(super) partial: Vec<u8>,
}

impl Wire {
    pub(super) fn new(stream: UnixStream) -> Self {
        Self {
            reader: BufReader::new(stream),
            partial: Vec::new(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Ended {
    ServeClosed,
    Failed(String),
}

enum IdleStep {
    Show(Push),
    Stray(ServerMsg),
    Quiet,
    End(Ended),
}

pub(super) fn next_frame(
    reader: &mut impl BufRead,
    partial: &mut Vec<u8>,
) -> Result<Option<ServerMsg>, Box<dyn Error>> {
    match reader.read_until(b'\n', partial) {
        Ok(0) => Err(Loss::Unanswered.into()),
        Ok(_) if partial.ends_with(b"\n") => {
            let frame = decode_frame::<ServerMsg>(std::str::from_utf8(partial)?.trim_end())?;
            partial.clear();
            Ok(Some(frame.body))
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

fn idle_step(_read: Result<Option<ServerMsg>, Box<dyn Error>>) -> IdleStep {
    IdleStep::Quiet
}

fn drain(_next: impl FnMut() -> IdleStep, _batch: usize) -> Vec<IdleStep> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::super::Loss;
    use super::*;
    use ralph_core::worker::{BlockedContent, PermissionOption};
    use ralph_server::chat::serve_proto::{encode_frame, WireReport};
    use std::collections::VecDeque;
    use std::io::{self, BufReader, Read};

    fn shown(step: IdleStep) -> Option<Push> {
        match step {
            IdleStep::Show(push) => Some(push),
            _ => None,
        }
    }

    fn line(text: &str) -> Option<Push> {
        Some(Push {
            line: text.into(),
            needs_user: None,
        })
    }

    fn pushed(msg: ServerMsg) -> Option<Push> {
        shown(idle_step(Ok(Some(msg))))
    }

    fn blocked(worker: &str, content: Option<BlockedContent>) -> ServerMsg {
        ServerMsg::Blocked {
            thread: None,
            label: None,
            worker: worker.into(),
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

    #[test]
    fn a_pushed_inbox_frame_at_the_idle_prompt_is_shown() {
        let inbox = ServerMsg::Inbox {
            thread: None,
            report: WireReport {
                worker: "external:stub".into(),
                at: "2026-12-04T00:00:00Z".into(),
                status: "report".into(),
                text: "STUBREPORT\n".into(),
            },
            unread: 1,
        };
        assert_eq!(
            pushed(inbox),
            line("main/external:stub report (1 unread): STUBREPORT")
        );
    }

    #[test]
    fn a_settled_worker_ask_at_the_idle_prompt_is_shown() {
        assert_eq!(pushed(blocked("w1", None)), line("w1 permission settled"));
    }

    #[test]
    fn a_held_chat_ask_at_the_idle_prompt_is_shown_with_its_request_id() {
        assert_eq!(
            pushed(blocked("@chat", Some(bash_ask()))),
            line("@chat blocked: Bash ls request r1 options allow_once")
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
                    needs_user: None,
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
