use super::hold;
use super::idle::{self, lock};
use super::printer::Printer;
use super::RemoteSession;
use crate::chat::pane::{Inbound, Outbound, Panel, QuestionId, QuestionText};
use crate::chat::queue::Queued;
use crate::frame::strip_ansi;
use crate::signal;
use ralph_core::chat_pair::QuestionKind;
use ralph_core::chat_pane::{reply_choice, Event};
use ralph_core::chat_surf::Trail;
use ralph_core::chat_thread::ThreadRef;
use ralph_core::program_resume::Departure;
use ralph_server::chat::serve_proto::{ClientMsg, HistoryOp, SendTarget, ServerMsg};
use ralph_server::warn::warn;
use std::collections::{HashMap, VecDeque};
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

fn save_unsent(
    lines: VecDeque<Queued>,
    mut append: impl FnMut(&ClientMsg) -> bool,
    mut print: impl FnMut(String),
) -> usize {
    let mut batches: HashMap<Option<ThreadRef>, Vec<String>> = HashMap::new();
    for queued in lines {
        let thread = match queued.target {
            SendTarget::Thread(thread) => Some(thread),
            SendTarget::Main | SendTarget::Attached => None,
        };
        batches.entry(thread).or_default().push(queued.line);
    }
    let mut saved = 0;
    for (thread, lines) in batches {
        let count = lines.len();
        let request = ClientMsg::History {
            thread,
            op: HistoryOp::Append { lines },
        };
        if append(&request) {
            saved += count;
        } else if let ClientMsg::History {
            thread,
            op: HistoryOp::Append { lines },
        } = request
        {
            let origin = thread.map_or_else(|| "main".to_string(), |thread| thread.to_string());
            for line in lines {
                print(format!(
                    "Unsent {}: {}",
                    origin.escape_debug(),
                    line.escape_debug()
                ));
            }
        }
    }
    saved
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

    fn pane_line(&self, queued: Queued) -> Option<String> {
        let origin = self
            .attached
            .borrow()
            .clone()
            .map_or(SendTarget::Main, SendTarget::Thread);
        if queued.target == origin {
            Some(queued.line)
        } else {
            self.panel()?.return_line(queued);
            None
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
                    Ok(Outbound::Line(queued)) => {
                        if let Some(line) = self.pane_line(queued) {
                            break line;
                        }
                        if panel.quit.get() {
                            return Ok(Departure::UserQuit);
                        }
                    }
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
                Ok(Outbound::Line(line)) => {
                    if !panel.return_line(line) {
                        break;
                    }
                }
                Ok(Outbound::Quit) => {
                    panel.quit.set(true);
                    break;
                }
                Err(RecvTimeoutError::Disconnected) => break,
                Ok(Outbound::Answer { .. }) | Err(RecvTimeoutError::Timeout) => {}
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
        let mut lost = self
            .typing
            .link
            .take()
            .map_or_else(VecDeque::new, |mut panel| panel.finish());
        let sent = self.typing.drain_sent();
        let target = self
            .attached
            .borrow()
            .clone()
            .map_or(SendTarget::Main, SendTarget::Thread);
        lost.extend(self.typing.leftover().into_iter().map(|line| Queued {
            target: target.clone(),
            line,
        }));
        self.pane_save(sent);
        let saved = save_unsent(
            lost,
            |request| {
                matches!(
                    Self::side(&self.target, request),
                    Ok(ServerMsg::History { .. })
                )
            },
            |text| eprintln!("{text}"),
        );
        if saved > 0 {
            ralph_server::warn::notice(format!("Saved {saved} unsent line(s) to the history"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::pane::QuestionId;
    use crate::chat::queue::Queued;
    use crate::chat::remote::tests::pair_session;
    use ralph_server::chat::serve_proto::SendTarget;
    use std::collections::VecDeque;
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

    impl From<&str> for Queued {
        fn from(line: &str) -> Self {
            Self {
                target: SendTarget::Main,
                line: line.into(),
            }
        }
    }

    #[test]
    fn lines_before_answer_return_once_in_order() {
        let (remote, outbound, inbound, _wire) = session();
        let side = SendTarget::Thread(ThreadRef::parse("side").unwrap());
        let a = Queued::from("same");
        let b = Queued {
            target: side.clone(),
            line: "same".into(),
        };
        let c = Queued::from("after");
        for line in [a.clone(), b.clone()] {
            outbound.send(Outbound::Line(line)).unwrap();
        }
        outbound.send(answer(1, "n")).unwrap();
        outbound.send(Outbound::Line(c.clone())).unwrap();
        assert_eq!(
            remote
                .pane_ask(QuestionKind::YesNo, "first", false)
                .as_deref(),
            Some("n")
        );
        assert!(matches!(inbound.try_recv(), Ok(Inbound::Ask { .. })));
        assert!(matches!(inbound.try_recv(), Ok(Inbound::Return(line)) if line == a));
        assert!(matches!(inbound.try_recv(), Ok(Inbound::Return(line)) if line == b));
        assert!(inbound.try_recv().is_err());
        let Outbound::Line(line) = remote.panel().unwrap().from.try_recv().unwrap() else {
            panic!("expected line")
        };
        assert_eq!(remote.pane_line(line), Some(c.line));
        assert!(remote.typing.drain_sent().is_empty());
        assert_eq!(remote.pane_line(b.clone()), None);
        assert!(matches!(inbound.try_recv(), Ok(Inbound::Return(line)) if line == b));
        outbound.send(Outbound::Line(a.clone())).unwrap();
        outbound
            .send(Outbound::Answer {
                id: QuestionId(2),
                answer: None,
            })
            .unwrap();
        assert_eq!(remote.pane_ask(QuestionKind::YesNo, "second", false), None);
        assert!(matches!(inbound.try_recv(), Ok(Inbound::Ask { .. })));
        assert!(matches!(inbound.try_recv(), Ok(Inbound::Return(line)) if line == a));
        assert!(inbound.try_recv().is_err());
        assert!(remote.typing.drain_sent().is_empty());
    }

    #[test]
    fn leave_saves_or_prints_each_unsent_line() {
        let (mut remote, outbound, inbound, _wire) = session();
        let side = ThreadRef::parse("side").unwrap();
        let main = Queued::from("main draft");
        let second = Queued::from("second draft");
        let threaded = Queued {
            target: SendTarget::Thread(side.clone()),
            line: "side\u{1b}draft\u{7}".into(),
        };
        outbound.send(Outbound::Line(main.clone())).unwrap();
        outbound.send(Outbound::Quit).unwrap();
        outbound.send(Outbound::Line(second.clone())).unwrap();
        outbound.send(Outbound::Line(threaded.clone())).unwrap();
        drop(outbound);
        assert_eq!(
            remote.pane_ask(QuestionKind::YesNo, "question", false),
            None
        );
        assert!(matches!(inbound.try_recv(), Ok(Inbound::Ask { .. })));
        assert!(matches!(inbound.try_recv(), Ok(Inbound::Return(line)) if line == main));
        assert!(matches!(inbound.try_recv(), Ok(Inbound::Withdraw(_))));
        drop(inbound);
        let panel = remote.typing.link.as_mut().unwrap();
        assert!(!panel.return_line(main.clone()));
        let lines = panel.finish();
        assert_eq!(
            lines,
            VecDeque::from([main.clone(), second.clone(), threaded.clone()])
        );
        let mut requests = Vec::new();
        let mut printed = Vec::new();
        let saved = save_unsent(
            lines,
            |request| {
                requests.push(request.clone());
                matches!(request, ClientMsg::History { thread: None, .. })
            },
            |text| printed.push(text),
        );
        assert_eq!(saved, 2);
        assert!(requests.contains(&ClientMsg::History {
            thread: None,
            op: HistoryOp::Append {
                lines: vec![main.line, second.line]
            }
        }));
        assert!(requests.contains(&ClientMsg::History {
            thread: Some(side),
            op: HistoryOp::Append {
                lines: vec![threaded.line]
            }
        }));
        let output = printed.join(" ");
        assert!(output.contains("side") && output.contains("draft"));
        assert!(!output.chars().any(char::is_control));
    }

    #[test]
    fn preloaded_line_survives_permission_wait() {
        let (remote, outbound, inbound, _wire) = session();
        outbound.send(Outbound::Line("draft".into())).unwrap();
        outbound.send(answer(1, "n")).unwrap();
        drop(outbound);
        assert_eq!(
            remote
                .pane_ask(QuestionKind::YesNo, "question", false)
                .as_deref(),
            Some("n")
        );
        assert!(matches!(inbound.try_recv(), Ok(Inbound::Ask { .. })));
        assert!(
            inbound.try_recv().is_ok(),
            "the preloaded line must be returned"
        );
        assert!(inbound.try_recv().is_err());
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
