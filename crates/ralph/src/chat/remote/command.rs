use super::close::unanswered;
use super::{attached_after, Loss, Refused, RemoteSession};
use ralph_core::chat_surf::{Place, Trail};
use ralph_server::chat::serve_proto::{ClientMsg, ServerMsg, ThreadCmd};
use std::error::Error;

impl RemoteSession {
    pub(super) fn trail(&self) -> Trail {
        Trail::new(
            self.attached.borrow().clone(),
            self.earlier.borrow().clone(),
        )
    }

    pub(super) fn set_trail(&self, trail: Trail) {
        *self.attached.borrow_mut() = trail.thread();
        *self.earlier.borrow_mut() = trail.earlier().cloned();
    }

    pub(super) fn hand_back(&self, trail: Trail, connected: bool) {
        if !connected {
            self.set_trail(trail);
            return;
        }
        let cmd = trail
            .thread()
            .map_or(ThreadCmd::Main, |name| ThreadCmd::Switch { name });
        match self.thread(cmd) {
            Ok(Some(_)) => self.set_trail(trail),
            Ok(None) => {}
            Err(error) => self.printer.line(&error.to_string()),
        }
    }

    pub(super) fn thread(&self, cmd: ThreadCmd) -> Result<Option<String>, Box<dyn Error>> {
        let Some(reply) = self.ask(&ClientMsg::Thread(cmd.clone()))? else {
            return Ok(None);
        };
        match reply {
            ServerMsg::Done { message } => {
                let trail = self.trail();
                let next = attached_after(trail.thread(), &cmd);
                let to = next.map_or(Place::Main, Place::Thread);
                self.set_trail(trail.moved(to));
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
