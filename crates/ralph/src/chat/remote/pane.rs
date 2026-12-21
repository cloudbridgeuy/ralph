use super::printer::Printer;
use super::{Flow, RemoteSession};
use crate::frame::strip_ansi;
use ralph_core::chat_pair::{answer_line, asks_again, pending_hint, PairId, QuestionKind};
use ralph_core::chat_runs::Lands;
use ralph_core::serve_access::ConnectTarget;
use ralph_server::chat::ask::Ask;
use ralph_server::chat::serve_proto::{ClientMsg, ServerMsg, Shows, WireScreen};
use std::io::{self, Write};

const CLEAR_ROW_ABOVE: &str = "\x1b[1A\r\x1b[2K";

pub(super) fn relayed(
    target: &ConnectTarget,
    pair: Option<&PairId>,
    printed: &str,
    shows: Shows,
) -> bool {
    shown_on(target, pair, wire_screen(printed, None), shows)
}

pub(super) fn wire_screen(printed: &str, title: Option<String>) -> WireScreen {
    let styled = printed.strip_suffix('\n').unwrap_or(printed);
    WireScreen {
        text: strip_ansi(styled),
        styled: styled.to_string(),
        title,
    }
}

pub(super) fn shown_on(
    target: &ConnectTarget,
    pair: Option<&PairId>,
    screen: WireScreen,
    shows: Shows,
) -> bool {
    let Some(pair) = pair else {
        return false;
    };
    let show = ClientMsg::Show {
        pair: pair.clone(),
        screen,
        shows,
    };
    matches!(
        RemoteSession::side(target, &show),
        Ok(ServerMsg::Shown { outputs }) if outputs > 0
    )
}

pub(super) fn say(
    printer: &dyn Printer,
    target: &ConnectTarget,
    pair: Option<&PairId>,
    lands: Lands,
    text: &str,
) {
    if lands == Lands::Prompt || !relayed(target, pair, text, Shows::Result) {
        printer.line(&text);
    }
}

impl RemoteSession {
    pub(super) fn relayed(&self, printed: &str, shows: Shows) -> bool {
        relayed(&self.target, self.pair.as_ref(), printed, shows)
    }

    pub(super) fn show(&self, printed: &str) {
        if !self.relayed(printed, Shows::Result) {
            self.printer.text(&printed);
        }
    }

    pub(super) fn say(&self, lands: Lands, text: &str) {
        say(
            self.printer.as_ref(),
            &self.target,
            self.pair.as_ref(),
            lands,
            text,
        );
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

    pub(super) fn ask_with(
        &self,
        ask: &mut dyn Ask,
        kind: QuestionKind,
        question: &str,
    ) -> Option<String> {
        let hinted = self.relayed(question, Shows::Question);
        let answer = match (self.typing.link.is_some(), hinted) {
            (true, _) => self.pane_answer(kind, question, hinted),
            (false, true) => self.hinted(ask, kind, question),
            (false, false) => ask.answer(question),
        };
        self.answered(answer.as_deref());
        answer
    }

    fn hinted(&self, ask: &mut dyn Ask, kind: QuestionKind, question: &str) -> Option<String> {
        let hint = format!("{} ", pending_hint(kind));
        loop {
            let answer = ask.answer(&hint);
            self.clear_hint();
            if !answer.as_deref().is_some_and(asks_again) {
                return answer;
            }
            self.printer.line(&question);
        }
    }

    pub(super) fn clear_hint(&self) {
        if self.stdout_is_tty {
            let mut out = io::stdout();
            let _ = write!(out, "{CLEAR_ROW_ABOVE}");
            let _ = out.flush();
        }
    }

    pub(super) fn answered(&self, answer: Option<&str>) {
        self.relayed(&answer_line(answer), Shows::Answer);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::at;
    use super::*;

    #[test]
    fn text_stays_in_this_pane_without_a_pair_or_a_serve_that_shows_it() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("serve.sock");
        let pair = PairId::parse("calm-otter").unwrap();
        assert!(!relayed(
            &at(&socket),
            None,
            "No live workers.\n",
            Shows::Result
        ));
        assert!(!relayed(
            &at(&socket),
            Some(&pair),
            "No live workers.\n",
            Shows::Result
        ));
    }
}
