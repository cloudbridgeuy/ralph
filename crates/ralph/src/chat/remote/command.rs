use super::close::unanswered;
use super::{Loss, RemoteSession};
use ralph_server::chat::serve_proto::{ClientMsg, ServerMsg};
use std::error::Error;

impl RemoteSession {
    pub(super) fn command(
        &self,
        line: &str,
        width: usize,
    ) -> Result<Option<String>, Box<dyn Error>> {
        let request = ClientMsg::Command {
            thread: self.attached.borrow().clone(),
            line: line.to_string(),
            width: u16::try_from(width).unwrap_or(u16::MAX),
        };
        let reply = self
            .ask(&request)
            .map_err(unanswered)
            .inspect_err(|error| {
                if error.is::<Loss>() {
                    println!("connection lost, {} may or may not have run", line.trim());
                }
            })?;
        match reply {
            None => Ok(None),
            Some(ServerMsg::Screen(screen)) => {
                Ok(Some(screen.for_terminal(self.stdout_is_tty).to_string()))
            }
            Some(ServerMsg::Error { message }) => Ok(Some(message)),
            Some(_) => Err("ralph serve did not answer the command".into()),
        }
    }
}
