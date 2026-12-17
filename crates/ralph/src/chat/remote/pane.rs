use super::{Flow, RemoteSession};
use crate::frame::strip_ansi;
use ralph_core::chat_pair::{answer_line, pending_hint, PairId};
use ralph_core::chat_runs::Lands;
use ralph_server::chat::ask::Ask;
use ralph_server::chat::serve_proto::{ClientMsg, ServerMsg, WireScreen};
use std::io::{self, Write};
use std::path::Path;

const CLEAR_ROW_ABOVE: &str = "\x1b[1A\r\x1b[2K";

pub(super) fn relayed(socket: &Path, pair: Option<&PairId>, printed: &str) -> bool {
    let Some(pair) = pair else {
        return false;
    };
    let styled = printed.strip_suffix('\n').unwrap_or(printed);
    let screen = WireScreen {
        text: strip_ansi(styled),
        styled: styled.to_string(),
    };
    let show = ClientMsg::Show {
        pair: pair.clone(),
        screen,
    };
    matches!(
        RemoteSession::side(socket, &show),
        Ok(ServerMsg::Shown { outputs }) if outputs > 0
    )
}

pub(super) fn say(socket: &Path, pair: Option<&PairId>, lands: Lands, text: &str) {
    if lands == Lands::Prompt || !relayed(socket, pair, text) {
        println!("{text}");
    }
}

impl RemoteSession {
    pub(super) fn relayed(&self, printed: &str) -> bool {
        relayed(&self.socket, self.pair.as_ref(), printed)
    }

    pub(super) fn show(&self, printed: &str) {
        if !self.relayed(printed) {
            print!("{printed}");
        }
    }

    pub(super) fn say(&self, lands: Lands, text: &str) {
        say(&self.socket, self.pair.as_ref(), lands, text);
    }

    pub(super) fn say_or_exit(&self, lands: Lands, reply: Option<String>) -> Flow {
        match reply {
            Some(text) => {
                self.say(lands, &text);
                Flow::Continue
            }
            None => Flow::Exit,
        }
    }

    pub(super) fn ask_with(&self, ask: &mut dyn Ask, question: &str) -> Option<String> {
        if !self.relayed(question) {
            return ask.answer(question);
        }
        let answer = ask.answer(&format!("{} ", pending_hint(question)));
        self.answered(answer.as_deref());
        answer
    }

    pub(super) fn answered(&self, answer: Option<&str>) {
        if self.stdout_is_tty {
            let mut out = io::stdout();
            let _ = write!(out, "{CLEAR_ROW_ABOVE}");
            let _ = out.flush();
        }
        self.relayed(&answer_line(answer));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_stays_in_this_pane_without_a_pair_or_a_serve_that_shows_it() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("serve.sock");
        let pair = PairId::parse("calm-otter").unwrap();
        assert!(!relayed(&socket, None, "No live workers.\n"));
        assert!(!relayed(&socket, Some(&pair), "No live workers.\n"));
    }
}
