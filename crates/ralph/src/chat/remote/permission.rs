use super::local::colored;
use super::RemoteSession;
use crate::ansi::{fg, BOLD, DIM, RESET};
use crate::chat::terminal::{poll_input, read_input, Input, PartialMode, POLL_MS};
use crate::highlight::ThemeConfig;
use crate::signal;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_answer::AnswerTarget;
use ralph_core::chat_pair::{asks_again, pending_hint, QuestionKind};
use ralph_core::serve_access::ConnectTarget;
use ralph_core::worker::{
    always_confirm_prompt, confirm_always_key, missing_from_options, permission_card,
    single_key_choice, BlockedContent, CardContext, Choice, Classes, ConfirmKey, PermissionCard,
};
use ralph_server::chat::serve_proto::{
    decode_frame, encode_frame, ClientMsg, ServerMsg, Shows, VERSION,
};
use ralph_server::chat::serve_stream::ServeStream;
use ralph_server::warn::{notice, warn};
use std::io::{self, BufRead, BufReader, IsTerminal, Write};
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

fn trim_trailing_newline(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && matches!(bytes[end - 1], b'\r' | b'\n') {
        end -= 1;
    }
    &bytes[..end]
}

fn chat_key_choice(bytes: &[u8]) -> Option<Choice> {
    single_key_choice(trim_trailing_newline(bytes))
}

fn chosen_key(choice: Choice) -> &'static str {
    match choice {
        Choice::AllowOnce => "y",
        Choice::Deny => "n",
        Choice::AllowAlways => "a",
    }
}

fn read_chat_choice(prompt: &str) -> Option<(Choice, bool)> {
    let _mode = io::stdin().is_terminal().then(PartialMode::enter).flatten();
    write_prompt(prompt);
    let bytes = read_key_bytes();
    write_prompt("\n");
    chosen_choice(&bytes?)
}

fn chosen_choice(bytes: &[u8]) -> Option<(Choice, bool)> {
    let submitted = trim_trailing_newline(bytes).len() < bytes.len();
    chat_key_choice(bytes).map(|choice| (choice, submitted))
}

fn asks_again_key(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok_and(asks_again)
}

fn read_key_bytes() -> Option<Vec<u8>> {
    let cancel = CancelToken::default();
    let _armed = signal::arm(&cancel);
    loop {
        if signal::is_terminated() || cancel.is_cancelled() {
            return None;
        }
        match poll_input(POLL_MS) {
            Input::Closed => return None,
            Input::Idle => {}
            Input::Ready => {
                let bytes = read_input();
                return (!bytes.is_empty()).then_some(bytes);
            }
        }
    }
}

fn write_prompt(prompt: &str) {
    let mut out = io::stdout();
    let _ = write!(out, "{prompt}");
    let _ = out.flush();
}

pub(super) fn confirm_always(missing: Classes) -> bool {
    let _mode = io::stdin().is_terminal().then(PartialMode::enter).flatten();
    write_prompt(&format!("{} ", always_confirm_prompt(missing)));
    loop {
        let Some(bytes) = read_key_bytes() else {
            write_prompt("\n");
            return false;
        };
        match confirm_always_key(trim_trailing_newline(&bytes)) {
            Some(ConfirmKey::Confirm) => {
                write_prompt("\n");
                return true;
            }
            Some(ConfirmKey::Cancel) => {
                write_prompt("\n");
                return false;
            }
            None => {}
        }
    }
}

impl RemoteSession {
    pub(super) fn answer_chat_ask(&self, content: &BlockedContent) {
        let card = format_chat_ask(content, colored(self.stdout_is_tty), self.stdout_is_tty);
        let allow_always = content
            .options
            .iter()
            .any(|option| option.option_id == ralph_core::worker::ALLOW_ALWAYS);
        let (prompt, kind) = if allow_always {
            (PROMPT, QuestionKind::YesNoAlways)
        } else {
            ("Allow? [y]es once / [n]o: ", QuestionKind::YesNo)
        };
        let question = format!("{card}\n{prompt}");
        let hinted = self.relayed(&question, Shows::Question);
        let chosen = loop {
            let chosen = match (self.typing.link.is_some(), hinted) {
                (true, _) => self.pane_choice(&card, &question, (prompt, kind), hinted),
                (false, true) => self.read_hinted_choice(&question, kind),
                (false, false) => {
                    notice(&card);
                    read_chat_choice(prompt)
                }
            };
            if allow_always || !matches!(chosen, Some((Choice::AllowAlways, _))) {
                break chosen;
            }
        };
        self.answered(chosen.map(|(choice, _)| chosen_key(choice)));
        let Some((choice, submitted)) = chosen else {
            return;
        };
        if signal::is_terminated() {
            return;
        }
        let missing = missing_from_options(&content.options);
        if choice == Choice::AllowAlways
            && !submitted
            && missing != Classes::default()
            && !self.confirm_always_here(missing)
        {
            notice("Cancelled.");
            return;
        }
        let reply = Self::side(
            &self.target,
            &ClientMsg::Answer {
                thread: self.attached.borrow().clone(),
                worker: AnswerTarget::Chat.to_string(),
                request: content.request_id.clone(),
                option: choice.option_id().to_string(),
            },
        );
        match reply {
            Ok(ServerMsg::Done { message }) => notice(message),
            Ok(ServerMsg::Error { message }) => warn(message),
            Ok(_) => warn("ralph serve did not answer the answer request"),
            Err(error) => warn(format!("Failed to answer the ask: {error}")),
        }
    }

    fn pane_choice(
        &self,
        card: &str,
        question: &str,
        (prompt, kind): (&str, QuestionKind),
        hinted: bool,
    ) -> Option<(Choice, bool)> {
        if !hinted {
            notice(card);
            self.printer.line(&prompt);
        }
        loop {
            let answer = self.pane_ask(kind, question, hinted)?;
            let bytes = answer.as_bytes();
            if !hinted || !asks_again_key(bytes) {
                return chosen_choice(bytes);
            }
            self.printer.line(&question);
        }
    }

    fn confirm_always_here(&self, missing: Classes) -> bool {
        if self.typing.link.is_none() {
            return confirm_always(missing);
        }
        let question = always_confirm_prompt(missing);
        self.printer.line(&question);
        loop {
            let Some(answer) = self.pane_ask(QuestionKind::YesNo, &question, false) else {
                return false;
            };
            match confirm_always_key(trim_trailing_newline(answer.as_bytes())) {
                Some(ConfirmKey::Confirm) => return true,
                Some(ConfirmKey::Cancel) => return false,
                None => {}
            }
        }
    }

    fn read_hinted_choice(&self, question: &str, kind: QuestionKind) -> Option<(Choice, bool)> {
        let _mode = io::stdin().is_terminal().then(PartialMode::enter).flatten();
        let hint = format!("{} ", pending_hint(kind));
        loop {
            write_prompt(&hint);
            let bytes = read_key_bytes();
            write_prompt("\n");
            self.clear_hint();
            let bytes = bytes?;
            if !asks_again_key(&bytes) {
                return chosen_choice(&bytes);
            }
            write_prompt(&format!("{question}\n"));
        }
    }

    pub(super) fn side(target: &ConnectTarget, msg: &ClientMsg) -> io::Result<ServerMsg> {
        let mut stream = ServeStream::dial(target)?;
        stream.set_read_timeout(Some(SIDE_READ_TIMEOUT))?;
        for (id, frame) in [&ClientMsg::Hello { proto: VERSION }, msg]
            .into_iter()
            .enumerate()
        {
            stream.write_all(encode_frame(id as u64 + 1, frame).as_bytes())?;
        }
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        let mut greeted = false;
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
            }
            let frame = decode_frame::<ServerMsg>(&line).map_err(io::Error::other)?;
            if !greeted {
                if frame.id != 1 || !matches!(frame.body, ServerMsg::Hello { .. }) {
                    return Err(io::Error::other("ralph serve did not answer hello"));
                }
                greeted = true;
                continue;
            }
            if frame.id == 0 {
                continue;
            }
            return Ok(frame.body);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn y_n_a_map_to_the_gate_options() {
        assert_eq!(
            chat_key_choice(b"y").map(Choice::option_id),
            Some("allow_once")
        );
        assert_eq!(chat_key_choice(b"N\n").map(Choice::option_id), Some("deny"));
        assert_eq!(
            chat_key_choice(b"a").map(Choice::option_id),
            Some("allow_always")
        );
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
    fn remote_chat_ask_answers_on_single_keystroke_without_enter() {
        assert_eq!(chat_key_choice(b"y"), Some(Choice::AllowOnce));
        assert_eq!(chat_key_choice(b"n"), Some(Choice::Deny));
        assert_eq!(chat_key_choice(b"a"), Some(Choice::AllowAlways));
        assert_eq!(chat_key_choice(b"n\r"), Some(Choice::Deny));
        assert_eq!(chat_key_choice(b"yes"), None);
        assert_eq!(chat_key_choice(b"x\r"), None);
    }

    #[test]
    fn any_other_line_sends_no_answer() {
        assert_eq!(chat_key_choice(b"maybe"), None);
        assert_eq!(chat_key_choice(b""), None);
        assert_eq!(chat_key_choice(b"\r"), None);
    }
}
