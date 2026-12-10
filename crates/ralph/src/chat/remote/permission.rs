use super::local::colored;
use super::RemoteSession;
use crate::ansi::{fg, BOLD, DIM, RESET};
use crate::chat::schedule::Keyboard;
use crate::highlight::ThemeConfig;
use crate::signal;
use ralph_core::chat_answer::AnswerTarget;
use ralph_core::worker::{
    permission_card, BlockedContent, CardContext, Choice, Classes, PermissionCard,
};
use ralph_server::chat::ask::Ask;
use ralph_server::chat::serve_proto::{decode_frame, encode_frame, ClientMsg, ServerMsg, VERSION};
use ralph_server::warn::{notice, warn};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

const PROMPT: &str = "Allow? [y]es once / [n]o / [a]lways: ";
const SIDE_READ_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) fn paint_card(card: &PermissionCard, theme: &ThemeConfig, color: bool) -> String {
    if !color {
        return card.plain();
    }
    let accent = fg(theme.palette().blocked);
    let bar = if accent.is_empty() {
        "\u{2502}".to_string()
    } else {
        format!("{accent}\u{2502}{RESET}")
    };
    let mut lines = Vec::with_capacity(2 + card.detail_lines.len());
    lines.push(format!("{bar} {accent}{BOLD}{}{RESET}", card.header));
    for detail in &card.detail_lines {
        lines.push(format!("{bar}   {detail}"));
    }
    if let Some(keys) = &card.keys_hint {
        lines.push(format!("{bar}   {DIM}{keys}{RESET}"));
    }
    if let Some(fallback) = &card.fallback {
        lines.push(format!("{bar}   {DIM}{fallback}{RESET}"));
    }
    lines.join("\n")
}

pub(super) fn format_chat_ask(content: &BlockedContent, color: bool, tty: bool) -> String {
    let card = permission_card(
        content,
        &CardContext {
            thread: None,
            worker: &AnswerTarget::Chat.to_string(),
            missing: Classes::default(),
            show_fallback: !tty,
        },
    );
    paint_card(&card, &ThemeConfig::from_config_and_env(), color)
}

fn chat_option(line: Option<&str>) -> Option<&'static str> {
    line.and_then(Choice::from_key).map(Choice::option_id)
}

impl RemoteSession {
    pub(super) fn answer_chat_ask(&self, content: &BlockedContent) {
        notice(format_chat_ask(
            content,
            colored(self.stdout_is_tty),
            self.stdout_is_tty,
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
    fn paint_card_styles_header_and_hides_fallback_on_interactive_tty() {
        let content = BlockedContent {
            request_id: "fc4a5fb665d62fd766071cfb1cf83852".into(),
            tool: "run_command".into(),
            summary: "Check git\ngit status".into(),
            options: ralph_core::worker::gate_options(ralph_core::worker::Classes::default()),
            pending: Vec::new(),
        };
        let styled = format_chat_ask(&content, true, true);
        assert!(styled.contains("\x1b["), "{styled}");
        assert!(styled.contains("Check git"), "{styled}");
        assert!(
            !styled.contains("fc4a5fb665d62fd766071cfb1cf83852"),
            "{styled}"
        );
        let plain = format_chat_ask(&content, false, false);
        assert!(!plain.contains("\x1b["), "{plain}");
        assert!(
            plain.contains("/answer @chat fc4a5fb665d62fd766071cfb1cf83852"),
            "{plain}"
        );
    }

    #[test]
    fn any_other_line_sends_no_answer() {
        assert_eq!(chat_option(Some("maybe")), None);
        assert_eq!(chat_option(Some("")), None);
        assert_eq!(chat_option(None), None);
    }
}
