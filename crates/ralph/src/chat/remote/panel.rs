use super::hold;
use super::idle::{self, lock};
use super::printer::Printer;
use super::RemoteSession;
use crate::chat::pane::{Inbound, Outbound, Panel, QuestionId, QuestionText};
use crate::frame::strip_ansi;
use crate::signal;
use ralph_core::chat_pair::QuestionKind;
use ralph_core::chat_pane::{reply_choice, Event};
use ralph_core::chat_surf::Trail;
use ralph_core::chat_thread::ThreadRef;
use ralph_core::program_resume::Departure;
use ralph_server::chat::serve_proto::{ClientMsg, HistoryOp, ServerMsg};
use ralph_server::warn::warn;
use std::error::Error;
use std::fmt::Display;
use std::sync::mpsc::{RecvTimeoutError, Sender};
use std::time::Instant;

pub(super) struct PanePrinter(pub(super) Sender<Inbound>);

impl PanePrinter {
    fn post(&self, text: &dyn Display) {
        let plain = strip_ansi(&text.to_string());
        let plain = plain.trim_end();
        if !plain.trim().is_empty() {
            let _ = self.0.send(Inbound::Event(Event::Kept(plain.to_string())));
        }
    }
}

impl Printer for PanePrinter {
    fn line(&self, text: &dyn Display) {
        self.post(text);
    }

    fn text(&self, text: &dyn Display) {
        self.post(text);
    }
}

fn history_lines(remote: &RemoteSession, thread: Option<ThreadRef>) -> Vec<String> {
    let request = ClientMsg::History {
        thread,
        op: HistoryOp::Load,
    };
    match remote.ask(&request) {
        Ok(Some(ServerMsg::History { lines })) => lines,
        _ => Vec::new(),
    }
}

impl RemoteSession {
    fn panel(&self) -> Option<&Panel> {
        self.typing.link.as_ref()
    }

    pub(super) fn pane_history(&self) -> Vec<String> {
        history_lines(self, self.attached.borrow().clone())
    }

    fn pane_save(&self, lines: Vec<String>) -> bool {
        if lines.is_empty() {
            return true;
        }
        let request = ClientMsg::History {
            thread: self.attached.borrow().clone(),
            op: HistoryOp::Append { lines },
        };
        let saved = matches!(
            Self::side(&self.target, &request),
            Ok(ServerMsg::History { .. })
        );
        if !saved {
            warn("Failed to save chat history");
        }
        saved
    }

    fn pane_ready(&self, shown: &mut Trail) {
        let Some(panel) = self.panel() else {
            return;
        };
        self.pane_save(self.typing.drain_sent());
        let trail = self.trail();
        let attached = trail.thread();
        if *shown != trail {
            let thread_changed = shown.thread() != attached;
            *shown = trail.clone();
            let _ = panel.to.send(Inbound::Thread(trail));
            if thread_changed {
                let _ = panel
                    .to
                    .send(Inbound::History(history_lines(self, attached.clone())));
            }
        }
        lock(&self.stream).live.watch(attached, Instant::now());
        self.queued_to_draft();
        if let Some(text) = self.prefill.take() {
            let _ = panel.to.send(Inbound::Draft(text));
        }
    }

    fn pane_upkeep(&self) {
        idle::listen(&self.stream, &self.target, &self.alert);
        let fresh = lock(&self.stream).fresh_bar().cloned();
        self.shown.term.follow(fresh.as_ref());
        self.alert.sync();
        if let Some(bar) = fresh {
            self.alert.sync_remote(bar.mute);
        }
    }

    pub(super) fn converse_in_pane(&self) -> Result<Departure, Box<dyn Error>> {
        let Some(panel) = self.panel() else {
            return Ok(Departure::Restart);
        };
        let mut shown = self.trail();
        loop {
            if panel.quit.get() {
                return Ok(Departure::UserQuit);
            }
            self.pane_ready(&mut shown);
            let line = loop {
                if signal::is_terminated() {
                    return Ok(Departure::Restart);
                }
                self.pane_upkeep();
                match panel.from.recv_timeout(super::POLL) {
                    Ok(Outbound::Line(line)) => break line,
                    Ok(Outbound::Quit) => return Ok(Departure::UserQuit),
                    Ok(Outbound::Answer { .. }) | Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return Ok(Departure::Restart),
                }
            };
            self.typing.note_sent(line.clone());
            self.shown.term.unanswered();
            if let Some(how) = hold::converse(self, line)? {
                return Ok(how);
            }
        }
    }

    pub(super) fn pane_ask(
        &self,
        kind: QuestionKind,
        question: &str,
        hinted: bool,
    ) -> Option<String> {
        let panel = self.panel()?;
        if panel.quit.get() {
            return None;
        }
        let id = QuestionId(panel.next_question.get().checked_add(1)?);
        panel.next_question.set(id.0);
        panel
            .to
            .send(Inbound::Ask {
                id,
                text: QuestionText::new(question),
                kind,
                hinted,
            })
            .ok()?;
        loop {
            if signal::is_terminated() || lock(&self.stream).ended() {
                break;
            }
            match panel.from.recv_timeout(super::POLL) {
                Ok(Outbound::Answer {
                    id: reply_id,
                    answer,
                }) if reply_id == id => {
                    if lock(&self.stream).ended() || signal::is_terminated() {
                        break;
                    }
                    if answer
                        .as_deref()
                        .is_none_or(|value| reply_choice(kind, value).is_some())
                    {
                        return answer;
                    }
                }
                Ok(Outbound::Quit) => {
                    panel.quit.set(true);
                    break;
                }
                Err(RecvTimeoutError::Disconnected) => break,
                Ok(Outbound::Answer { .. } | Outbound::Line(_))
                | Err(RecvTimeoutError::Timeout) => {}
            }
        }
        let _ = panel.to.send(Inbound::Withdraw(id));
        None
    }

    pub(super) fn pane_answer(
        &self,
        kind: QuestionKind,
        question: &str,
        hinted: bool,
    ) -> Option<String> {
        if !hinted {
            self.printer.line(&question);
        }
        self.pane_ask(kind, question, hinted)
    }

    pub(super) fn leave_pane(&mut self) {
        let sent = self.typing.drain_sent();
        let lost = self.typing.leftover();
        let count = lost.len();
        let saved = self.pane_save(sent.into_iter().chain(lost).collect());
        drop(self.typing.link.take());
        if saved && count > 0 {
            ralph_server::warn::notice(format!("Saved {count} unsent line(s) to the history"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::pane::QuestionId;
    use crate::chat::remote::tests::pair_session;
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::time::Duration;

    fn session() -> (
        RemoteSession,
        Sender<Outbound>,
        Receiver<Inbound>,
        std::os::unix::net::UnixStream,
    ) {
        let (mut remote, wire) = pair_session(Duration::from_millis(20));
        let (to, inbound) = channel();
        let (outbound, from) = channel();
        remote.typing.link = Some(Panel::for_test(to, from));
        (remote, outbound, inbound, wire)
    }

    fn answer(id: u64, text: &str) -> Outbound {
        Outbound::Answer {
            id: QuestionId(id),
            answer: Some(text.into()),
        }
    }

    #[test]
    fn pane_rejects_unoffered_and_nonliteral_replies() {
        for kind in [QuestionKind::YesNo, QuestionKind::YesNoAlways] {
            for invalid in ["Y", "y\r", "?", "yes"] {
                let (remote, outbound, _inbound, _wire) = session();
                outbound.send(answer(1, invalid)).unwrap();
                outbound.send(answer(1, "n")).unwrap();
                assert_eq!(
                    remote.pane_ask(kind, "question", false).as_deref(),
                    Some("n")
                );
            }
        }
        let (remote, outbound, _inbound, _wire) = session();
        outbound.send(answer(1, "a")).unwrap();
        outbound.send(answer(1, "n")).unwrap();
        assert_eq!(
            remote
                .pane_ask(QuestionKind::YesNo, "question", false)
                .as_deref(),
            Some("n")
        );
    }

    #[test]
    fn every_reply_order_respects_id() {
        for first in ["y", "n"] {
            for stale_before_b in [true, false] {
                let (remote, outbound, _inbound, _wire) = session();
                let stale = if first == "y" { "n" } else { "y" };
                outbound.send(answer(1, first)).unwrap();
                assert_eq!(
                    remote.pane_ask(QuestionKind::YesNo, "A", false).as_deref(),
                    Some(first)
                );
                if stale_before_b {
                    outbound.send(answer(1, stale)).unwrap();
                }
                outbound.send(answer(2, "n")).unwrap();
                if !stale_before_b {
                    outbound.send(answer(1, stale)).unwrap();
                }
                drop(outbound);
                assert_eq!(
                    remote.pane_ask(QuestionKind::YesNo, "B", false).as_deref(),
                    Some("n")
                );
            }
        }
    }

    #[test]
    fn quit_and_disconnect_do_not_accept_late_answers() {
        for answer_first in [true, false] {
            let (remote, outbound, _inbound, _wire) = session();
            if answer_first {
                outbound.send(answer(1, "y")).unwrap();
            }
            outbound.send(Outbound::Quit).unwrap();
            if !answer_first {
                outbound.send(answer(1, "n")).unwrap();
            }
            drop(outbound);
            let result = remote.pane_ask(QuestionKind::YesNo, "question", false);
            if answer_first {
                assert_eq!(result.as_deref(), Some("y"));
                assert_eq!(remote.pane_ask(QuestionKind::YesNo, "next", false), None);
            } else {
                assert_eq!(result, None);
            }
            assert!(remote.typing.link.as_ref().unwrap().quit.get());
            assert!(matches!(remote.converse_in_pane(), Ok(Departure::UserQuit)));
        }
        for answer_first in [true, false] {
            let (remote, outbound, _inbound, _wire) = session();
            if answer_first {
                outbound.send(answer(1, "y")).unwrap();
                assert_eq!(
                    remote.pane_ask(QuestionKind::YesNo, "A", false).as_deref(),
                    Some("y")
                );
            }
            lock(&remote.stream).mark_dead();
            outbound
                .send(answer(if answer_first { 2 } else { 1 }, "n"))
                .unwrap();
            drop(outbound);
            assert_eq!(
                remote.pane_ask(QuestionKind::YesNo, "question", false),
                None
            );
        }
        let (remote, outbound, _inbound, _wire) = session();
        drop(outbound);
        assert_eq!(
            remote.pane_ask(QuestionKind::YesNo, "question", false),
            None
        );
    }

    #[test]
    fn a_question_carries_its_id_and_text() {
        let (remote, outbound, inbound, _wire) = session();
        for (id, kind) in [(1, QuestionKind::YesNo), (2, QuestionKind::YesNoAlways)] {
            outbound.send(answer(id, "n")).unwrap();
            assert_eq!(
                remote
                    .pane_ask(kind, "first\n\x1b[31msecond\x1b[0m\x07", true)
                    .as_deref(),
                Some("n")
            );
            let expected_kind = kind;
            match inbound.try_recv().unwrap() {
                Inbound::Ask {
                    id: actual,
                    text,
                    kind,
                    hinted,
                } => {
                    assert_eq!(actual, QuestionId(id));
                    assert_eq!(text.as_str(), "first\nsecond�");
                    assert_eq!(kind, expected_kind);
                    assert!(hinted);
                }
                _ => panic!("expected question"),
            }
        }
    }
}
