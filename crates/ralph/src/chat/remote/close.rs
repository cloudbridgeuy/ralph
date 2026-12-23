use super::{Loss, RemoteSession};
use crate::chat::schedule::Keyboard;
use crate::signal;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_pair::QuestionKind;
use ralph_core::chat_thread::{AutoMode, ThreadId, ThreadLabel, ThreadRef};
use ralph_core::chat_thread_auto::{close_answer, close_decision, settle_ask, settle_unsettled};
use ralph_core::chat_thread_cmd::CLOSE_IN_MAIN;
use ralph_core::serve_close::{CloseId, Consent};
use ralph_server::chat::serve_proto::{ClientMsg, ServerMsg, ThreadCmd};
use std::error::Error;

pub(super) fn close_request(
    attached: Option<&ThreadRef>,
    parsed: Result<Option<AutoMode>, String>,
) -> Result<ThreadCmd, String> {
    let auto = parsed?;
    attached
        .map(|name| ThreadCmd::Close {
            name: name.clone(),
            auto,
        })
        .ok_or_else(|| CLOSE_IN_MAIN.to_string())
}

pub(super) fn close_consent(answer: Option<&str>, terminated: bool) -> Option<Consent> {
    if terminated || answer.is_none() {
        return None;
    }
    Some(if close_answer(answer) {
        Consent::Yes
    } else {
        Consent::No
    })
}

pub(super) fn unanswered(error: Box<dyn Error>) -> Box<dyn Error> {
    if error.is::<Loss>() {
        Loss::Unanswered.into()
    } else {
        error
    }
}

pub(super) enum Closed {
    Said(String),
    Offer {
        name: ThreadLabel,
        thread: ThreadId,
        auto: AutoMode,
        id: CloseId,
    },
    Gone,
}

impl RemoteSession {
    pub(super) fn request_close(
        &self,
        parsed: Result<Option<AutoMode>, String>,
    ) -> Result<Closed, Box<dyn Error>> {
        let attached = self.attached.borrow().clone();
        let cmd = match close_request(attached.as_ref(), parsed) {
            Ok(cmd) => cmd,
            Err(message) => return Ok(Closed::Said(message)),
        };
        let Some(reply) = self.ask(&ClientMsg::Thread(cmd))? else {
            return Ok(Closed::Gone);
        };
        match reply {
            ServerMsg::CloseAsk {
                name,
                thread,
                auto,
                id,
            } => {
                self.set_trail(self.trail().dropped_to_main());
                self.refresh_web();
                Ok(Closed::Offer {
                    name,
                    thread,
                    auto,
                    id,
                })
            }
            ServerMsg::Error { message } => Err(super::Refused(message).into()),
            _ => Err("ralph serve did not answer the close request".into()),
        }
    }

    pub(super) fn send_settle(
        &self,
        thread: &ThreadId,
        id: CloseId,
        consent: Consent,
    ) -> Result<Option<String>, Box<dyn Error>> {
        let settle = ClientMsg::Thread(ThreadCmd::Settle {
            name: ThreadRef::of(thread),
            id,
            consent,
        });
        let reply = self.ask(&settle).map_err(unanswered)?;
        match reply {
            None => Ok(None),
            Some(ServerMsg::Done { message }) => {
                self.set_trail(self.trail().dropped_to_main());
                self.refresh_web();
                Ok(Some(message))
            }
            Some(ServerMsg::Error { message }) => Err(super::Refused(message).into()),
            Some(_) => Err("ralph serve did not answer the settle request".into()),
        }
    }

    pub(super) fn close(
        &self,
        parsed: Result<Option<AutoMode>, String>,
    ) -> Result<Option<String>, Box<dyn Error>> {
        let (name, thread, auto, id) = match self.request_close(parsed)? {
            Closed::Said(message) => return Ok(Some(message)),
            Closed::Gone => return Ok(None),
            Closed::Offer {
                name,
                thread,
                auto,
                id,
            } => (name, thread, auto, id),
        };
        let cancel = CancelToken::default();
        let _armed = signal::arm(&cancel);
        let named = name.with_id(thread.as_str());
        let question = settle_ask(&named, auto);
        let ask = || {
            close_decision(|| {
                self.ask_with(
                    &mut Keyboard { editor: &[] },
                    QuestionKind::YesNo,
                    &question,
                )
            })
        };
        let decision = self.asking_outside_a_turn(&cancel, ask).flatten();
        let terminated = signal::is_terminated();
        match decision.filter(|_| !terminated) {
            Some(consent) => self.send_settle(&thread, id, consent),
            None if terminated => Ok(None),
            None => Ok(Some(settle_unsettled(&named))),
        }
    }
}
