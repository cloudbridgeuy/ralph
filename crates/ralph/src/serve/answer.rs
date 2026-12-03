use super::Host;
use ralph_core::chat_answer::AnswerTarget;
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_thread::ThreadRef;
use ralph_core::worker::HANDOFF_TIMEOUT;
use ralph_server::chat::serve_proto::ServerMsg;
use ralph_server::subprocess::Outcome;
use ralph_server::workers::answer_permission as answer_worker_permission;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Answer {
    pub(super) thread: Option<ThreadRef>,
    pub(super) target: AnswerTarget,
    pub(super) request: String,
    pub(super) option: String,
}

pub(super) fn answer_permission(host: &Host, key: &SessionKey, answer: &Answer) -> ServerMsg {
    let Some(open) = host.sessions.get(key) else {
        return ServerMsg::Error {
            message: format!("{key} is not open"),
        };
    };
    match &answer.target {
        AnswerTarget::Chat => match open.gate.answer_permission(&answer.request, &answer.option) {
            Outcome::Refused(message) => ServerMsg::Error { message },
            answered => ServerMsg::Done {
                message: answered.report(&open.store),
            },
        },
        AnswerTarget::Worker(id) => match answer_worker_permission(
            &open.store,
            HANDOFF_TIMEOUT,
            id.as_str(),
            &answer.request,
            &answer.option,
        ) {
            Ok(message) => ServerMsg::Done { message },
            Err(e) => ServerMsg::Error {
                message: e.to_string(),
            },
        },
    }
}
