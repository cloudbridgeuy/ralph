use super::idle::lock;
use super::{read_push, show, RemoteSession};
use ralph_server::chat::serve_proto::{catch_up, ClientMsg, ServerMsg};
use std::error::Error;

impl RemoteSession {
    pub(super) fn missed(
        &self,
        stop: impl Fn() -> bool,
    ) -> Result<Option<Vec<ServerMsg>>, Box<dyn Error>> {
        let Some(reply) = self.ask_until(&ClientMsg::Standing, stop)? else {
            return Ok(None);
        };
        match reply {
            ServerMsg::Standing(standing) => {
                Ok(Some(catch_up(lock(&self.stream).heard(), &standing)))
            }
            ServerMsg::Error { message } => {
                let text = format!("Could not list missed blocks: {message}");
                Ok(Some(vec![ServerMsg::Notice { text }]))
            }
            _ => Err("ralph serve did not answer the standing request".into()),
        }
    }

    pub(super) fn report(&self, missed: &[ServerMsg]) {
        for msg in missed {
            lock(&self.stream).hear(msg);
            if let Some(push) = read_push(msg) {
                show(&self.alert, push);
            }
        }
    }
}
