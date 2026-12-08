use super::RemoteSession;
use crate::chat::schedule::Keyboard;
use crate::signal;
use ralph_core::chat_answer::AnswerTarget;
use ralph_core::worker::{blocked_notice, BlockedContent, Choice};
use ralph_server::chat::ask::Ask;
use ralph_server::chat::serve_proto::{decode_frame, encode_frame, ClientMsg, ServerMsg, VERSION};
use ralph_server::warn::{notice, warn};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

const PROMPT: &str = "Allow? [y]es once / [n]o / [a]lways: ";
const SIDE_READ_TIMEOUT: Duration = Duration::from_secs(5);

fn chat_option(line: Option<&str>) -> Option<&'static str> {
    line.and_then(Choice::from_key).map(Choice::option_id)
}

impl RemoteSession {
    pub(super) fn answer_chat_ask(&self, content: &BlockedContent) {
        notice(blocked_notice(
            None,
            &AnswerTarget::Chat.to_string(),
            Some(content),
        ));
        let line = Keyboard { editor: &[] }.answer(PROMPT);
        if signal::is_terminated() {
            return;
        }
        let Some(option) = chat_option(line.as_deref()) else {
            return;
        };
        let reply = Self::side(
            &self.socket,
            &ClientMsg::Answer {
                thread: self.attached.borrow().clone(),
                worker: AnswerTarget::Chat.to_string(),
                request: content.request_id.clone(),
                option: option.to_string(),
            },
        );
        match reply {
            Ok(ServerMsg::Done { message }) => notice(message),
            Ok(ServerMsg::Error { message }) => warn(message),
            Ok(_) => warn("ralph serve did not answer the answer request"),
            Err(error) => warn(format!("Failed to answer the ask: {error}")),
        }
    }

    pub(super) fn side(socket: &Path, msg: &ClientMsg) -> io::Result<ServerMsg> {
        let mut stream = UnixStream::connect(socket)?;
        stream.set_read_timeout(Some(SIDE_READ_TIMEOUT))?;
        for (id, frame) in [&ClientMsg::Hello { proto: VERSION }, msg]
            .into_iter()
            .enumerate()
        {
            stream.write_all(encode_frame(id as u64 + 1, frame).as_bytes())?;
        }
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        line.clear();
        reader.read_line(&mut line)?;
        decode_frame::<ServerMsg>(&line)
            .map(|frame| frame.body)
            .map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn y_n_a_map_to_the_gate_options() {
        assert_eq!(chat_option(Some("y")), Some("allow_once"));
        assert_eq!(chat_option(Some(" N ")), Some("deny"));
        assert_eq!(chat_option(Some("a")), Some("allow_always"));
    }

    #[test]
    fn any_other_line_sends_no_answer() {
        assert_eq!(chat_option(Some("maybe")), None);
        assert_eq!(chat_option(Some("")), None);
        assert_eq!(chat_option(None), None);
    }
}
