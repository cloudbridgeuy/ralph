use super::hold;
use super::idle::{self, lock};
use super::printer::Printer;
use super::RemoteSession;
use crate::chat::pane::{Inbound, Outbound, Panel};
use crate::frame::strip_ansi;
use crate::signal;
use ralph_core::chat_pair::{asks_again, QuestionKind};
use ralph_core::chat_pane::{Event, ToastLine};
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
        let event = match plain.contains('\n') {
            true => Some(Event::Notice(plain.to_string())),
            false => ToastLine::first_line(plain).map(Event::Changed),
        };
        if let Some(event) = event {
            let _ = self.0.send(Inbound::Event(event));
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

    fn pane_ready(&self, shown: &mut Option<ThreadRef>) {
        let Some(panel) = self.panel() else {
            return;
        };
        self.pane_save(self.typing.drain_sent());
        let attached = self.attached.borrow().clone();
        if *shown != attached {
            *shown = attached.clone();
            let _ = panel.to.send(Inbound::Thread(attached.clone()));
            let _ = panel
                .to
                .send(Inbound::History(history_lines(self, attached.clone())));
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
        let mut shown = self.attached.borrow().clone();
        loop {
            self.pane_ready(&mut shown);
            let line = loop {
                if signal::is_terminated() {
                    return Ok(Departure::Restart);
                }
                self.pane_upkeep();
                match panel.from.recv_timeout(super::POLL) {
                    Ok(Outbound::Line(line)) => break line,
                    Ok(Outbound::Quit) => return Ok(Departure::UserQuit),
                    Ok(Outbound::Answer(_)) | Err(RecvTimeoutError::Timeout) => {}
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

    pub(super) fn pane_ask(&self, kind: QuestionKind, hinted: bool) -> Option<String> {
        let panel = self.panel()?;
        panel.to.send(Inbound::Ask { kind, hinted }).ok()?;
        loop {
            if signal::is_terminated() {
                return None;
            }
            match panel.from.recv_timeout(super::POLL) {
                Ok(Outbound::Answer(answer)) => return answer,
                Ok(Outbound::Quit) | Err(RecvTimeoutError::Disconnected) => return None,
                Ok(Outbound::Line(_)) | Err(RecvTimeoutError::Timeout) => {}
            }
        }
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
        loop {
            let answer = self.pane_ask(kind, hinted);
            if !hinted || !answer.as_deref().is_some_and(asks_again) {
                return answer;
            }
            if let Some(panel) = self.panel() {
                let text = strip_ansi(question).trim_end().to_string();
                let _ = panel.to.send(Inbound::Event(Event::Notice(text)));
            }
        }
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
