use super::close::unanswered;
use super::local::{paint, Role};
use super::{Flow, RemoteSession};
use crate::chat::inbox::render_report;
use crate::chat::prompt::screen_columns;
use crate::signal;
use ralph_core::cancel::CancelToken;
use ralph_core::worker::Report;
use ralph_server::chat::serve_proto::{ClientMsg, Shows, WireScreen};
use std::error::Error;

impl RemoteSession {
    pub(super) fn report_turn(&self, request: ClientMsg) -> Result<Flow, Box<dyn Error>> {
        let cancel = CancelToken::default();
        let _armed = signal::arm(&cancel);
        let Some(reply) = self.exchange(&request, &cancel).map_err(unanswered)? else {
            return Ok(Flow::Exit);
        };
        if self.unanswered.take() {
            self.shown.term.unanswered();
        }
        self.show_screen(reply);
        Ok(Flow::Continue)
    }

    pub(super) fn show_screen(&self, reply: Option<WireScreen>) {
        if let Some(screen) = reply.filter(|screen| !screen.text.is_empty()) {
            self.printer.line(&screen.for_terminal(self.stdout_is_tty));
        }
    }
}

pub(super) fn show(remote: &RemoteSession, report: &Report) {
    paint(remote, Role::Agent, None, |display| {
        let rendered = render_report(report, display, screen_columns());
        match remote.pair {
            Some(_) => {
                remote.relayed(&rendered, Shows::Result);
            }
            None => remote.printer.line(&rendered),
        }
    });
}
