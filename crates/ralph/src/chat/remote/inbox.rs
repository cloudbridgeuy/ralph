use super::close::unanswered;
use super::{Flow, RemoteSession};
use crate::signal;
use ralph_core::cancel::CancelToken;
use ralph_server::chat::serve_proto::ClientMsg;
use std::error::Error;

impl RemoteSession {
    pub(super) fn read_inbox(&self, line: &str) -> Result<Flow, Box<dyn Error>> {
        let request = ClientMsg::Inbox {
            thread: self.attached.borrow().clone(),
            line: line.to_string(),
        };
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
