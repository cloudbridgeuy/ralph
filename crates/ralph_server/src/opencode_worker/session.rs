use super::random_bytes;
use crate::transport::http::HttpSse;
use crate::warn::warn;
use crate::worker_events::{push_event, Events};
use ralph_core::worker::{
    answer_decision_for, capabilities, decide, describe, parse_interrupted, permission_reply_body,
    permission_reply_path, session_missing, Capabilities, HarnessId, HeadlessWorker,
    PermissionAsked, SessionId, SessionNonce, WorkerCommand, WorkerEvent, WorkerId,
};
use serde_json::json;
use std::sync::PoisonError;

pub(super) struct SessionIdentity<'a> {
    pub(super) id: &'a WorkerId,
    pub(super) session_id: &'a SessionId,
    pub(super) process: &'a str,
}

pub(super) struct OpencodeSession {
    pub(super) id: WorkerId,
    pub(super) session_id: SessionId,
    pub(super) process: String,
    pub(super) api: Option<HttpSse>,
    pub(super) pending: Vec<PermissionAsked>,
    pub(super) caps: Capabilities,
    pub(super) events: Events,
}

pub(super) fn fresh_session_id(worker: &WorkerId) -> Result<SessionId, String> {
    random_bytes().map(|bytes| SessionId::fresh(worker, &SessionNonce::new(bytes)))
}

pub(super) fn post_prompt(api: &HttpSse, session_id: &SessionId, text: &str) -> Result<(), String> {
    let body = json!({ "text": text }).to_string();
    api.post_retrying(&format!("/api/session/{session_id}/prompt"), &body)
        .map(|_| ())
}

impl OpencodeSession {
    pub(super) fn new(
        identity: SessionIdentity<'_>,
        api: Option<HttpSse>,
        pending: Vec<PermissionAsked>,
        events: Events,
    ) -> Self {
        Self {
            id: identity.id.clone(),
            session_id: identity.session_id.clone(),
            process: identity.process.to_string(),
            api,
            pending,
            caps: capabilities(HarnessId::Opencode),
            events,
        }
    }

    fn api(&self) -> Result<&HttpSse, String> {
        self.api
            .as_ref()
            .ok_or_else(|| "the opencode server is not running".to_string())
    }

    fn interrupt(&self) -> Result<bool, String> {
        let body = self
            .api()?
            .post(&format!("/api/session/{}/interrupt", self.session_id), "")?;
        parse_interrupted(&body).ok_or_else(|| format!("unreadable interrupt reply: {body}"))
    }

    fn close(&self) -> Result<(), String> {
        match self
            .api()?
            .delete(&format!("/api/session/{}", self.session_id))
        {
            Err(message) if !session_missing(&message) => {
                Err(format!("could not delete the opencode session: {message}"))
            }
            _ => Ok(()),
        }
    }
}

impl HeadlessWorker for OpencodeSession {
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }

    fn send(&mut self, command: WorkerCommand) -> Result<(), String> {
        let command = decide(&self.caps, command).map_err(|event| match event {
            WorkerEvent::Unsupported { reason, .. } => reason,
            other => format!("{other:?}"),
        })?;
        match command {
            WorkerCommand::Prompt(text) => post_prompt(self.api()?, &self.session_id, &text),
            WorkerCommand::Interrupt(_) => {
                let outcome = self.interrupt();
                if let Err(message) = &outcome {
                    warn(format!(
                        "could not interrupt {}: {message}",
                        self.session_id
                    ));
                }
                let id = self.id.to_string();
                push_event(
                    &self.events,
                    WorkerEvent::Interrupted {
                        id,
                        outcome: outcome.ok(),
                    },
                );
                Ok(())
            }
            WorkerCommand::AnswerPermission(answer) => {
                let (request_id, decision) = answer_decision_for(
                    &self.process,
                    &self.pending,
                    &answer.request_id,
                    &answer.option_id,
                )?;
                self.api()?
                    .post_retrying(
                        &permission_reply_path(&self.session_id, &request_id),
                        &permission_reply_body(decision).to_string(),
                    )
                    .map(|_| ())
            }
            WorkerCommand::Close => {
                self.close()?;
                push_event(&self.events, WorkerEvent::Closed);
                Ok(())
            }
            WorkerCommand::Spawn(_) | WorkerCommand::Resume => Err(format!(
                "not sent: the host handles it ({})",
                describe(&self.caps, command.feature())
            )),
        }
    }

    fn poll(&mut self) -> Vec<WorkerEvent> {
        std::mem::take(&mut *self.events.lock().unwrap_or_else(PoisonError::into_inner))
    }
}
