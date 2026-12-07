use super::close::unanswered;
use super::{Flow, RemoteSession};
use crate::signal;
use ralph_core::cancel::CancelToken;
use ralph_server::chat::serve_proto::ClientMsg;
use std::error::Error;

impl RemoteSession {
    pub(super) fn report_turn(&self, request: ClientMsg) -> Result<Flow, Box<dyn Error>> {
        let cancel = CancelToken::default();
        let _armed = signal::arm(&cancel);
        let Some(reply) = self.exchange(&request, &cancel).map_err(unanswered)? else {
            return Ok(Flow::Exit);
        };
        if let Some(screen) = reply.filter(|screen| !screen.text.is_empty()) {
            println!("{}", screen.for_terminal(self.stdout_is_tty));
        }
        Ok(Flow::Continue)
    }
}
