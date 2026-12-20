use super::close::unanswered;
use super::{attached_after, Loss, Refused, RemoteSession};
use ralph_core::chat_thread::ThreadRef;
use ralph_server::chat::serve_proto::{ClientMsg, ServerMsg, ThreadCmd};
use std::error::Error;

impl RemoteSession {
    pub(super) fn hand_back(&self, thread: Option<ThreadRef>, connected: bool) {
        if !connected {
            *self.attached.borrow_mut() = thread;
            return;
        }
        let cmd = thread.map_or(ThreadCmd::Main, |name| ThreadCmd::Switch { name });
        if let Err(error) = self.thread(cmd) {
            self.printer.line(&error.to_string());
        }
    }

    pub(super) fn thread(&self, cmd: ThreadCmd) -> Result<Option<String>, Box<dyn Error>> {
        let Some(reply) = self.ask(&ClientMsg::Thread(cmd.clone()))? else {
            return Ok(None);
        };
        match reply {
            ServerMsg::Done { message } => {
                let current = self.attached.take();
                *self.attached.borrow_mut() = attached_after(current, &cmd);
                self.refresh_web();
                Ok(Some(message))
            }
            ServerMsg::Error { message } => Err(Refused(message).into()),
            _ => Err("ralph serve did not answer the thread request".into()),
        }
    }

    pub(super) fn command(
        &self,
        line: &str,
        width: usize,
    ) -> Result<Option<String>, Box<dyn Error>> {
        let request = ClientMsg::Command {
            thread: self.attached.borrow().clone(),
            line: line.to_string(),
            width: u16::try_from(width).unwrap_or(u16::MAX),
            links: crate::render::stdout_links(self.stdout_is_tty),
        };
        let reply = self
            .ask(&request)
            .map_err(unanswered)
            .inspect_err(|error| {
                if error.is::<Loss>() {
                    self.printer.line(&format_args!(
                        "connection lost, {} may or may not have run",
                        line.trim()
                    ));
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
