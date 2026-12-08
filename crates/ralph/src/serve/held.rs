use super::clients::{write_frame, Writer};
use super::connection::Action;
use super::open::{chat_ask, ChatAsk, Sessions};
use ralph_core::chat_answer::CHAT_TARGET;
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_thread::ThreadRef;
use ralph_core::worker::BlockedContent;
use ralph_server::chat::serve_proto::ServerMsg;
use ralph_server::subprocess::OutputGate;
use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum HeldReach {
    Nobody,
    EverySession,
    RefusedSend(SessionKey),
}

pub(super) fn held_reach(
    action: &Action,
    resolve: impl FnOnce(Option<&ThreadRef>) -> Option<SessionKey>,
) -> HeldReach {
    match action {
        Action::Status(_) => HeldReach::EverySession,
        Action::Send { thread, .. } | Action::Inbox { thread, .. } => {
            resolve(thread.as_ref()).map_or(HeldReach::Nobody, HeldReach::RefusedSend)
        }
        _ => HeldReach::Nobody,
    }
}

fn reached(
    reach: HeldReach,
    reply: &ServerMsg,
    open: Vec<(SessionKey, PathBuf)>,
) -> Vec<(SessionKey, PathBuf)> {
    match (reach, reply) {
        (HeldReach::EverySession, _) => open,
        (HeldReach::RefusedSend(sent), ServerMsg::Error { .. }) => {
            open.into_iter().filter(|(key, _)| *key == sent).collect()
        }
        _ => Vec::new(),
    }
}

pub(super) fn chat_frame(ask: &ChatAsk, content: BlockedContent) -> ServerMsg {
    ServerMsg::Blocked {
        thread: ask.thread.clone(),
        label: ask.label.clone(),
        worker: CHAT_TARGET.to_string(),
        content: Some(content),
    }
}

pub(super) fn held_asks(gate: &OutputGate, ask: &ChatAsk) -> Vec<ServerMsg> {
    gate.held()
        .into_iter()
        .map(|content| chat_frame(ask, content))
        .collect()
}

pub(super) fn reshow(
    sessions: &Sessions,
    writer: &Writer,
    reach: HeldReach,
    reply: &ServerMsg,
) -> std::io::Result<()> {
    for (key, dir) in reached(reach, reply, sessions.stores()) {
        let Some(open) = sessions.get(&key) else {
            continue;
        };
        let ask = chat_ask(&key, &dir);
        for frame in held_asks(&open.gate, &ask) {
            write_frame(writer, 0, &frame)?;
        }
    }
    Ok(())
}

pub(super) fn reply_then(written: std::io::Result<()>, then: impl FnOnce()) -> std::io::Result<()> {
    then();
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::answer::Answer;
    use ralph_core::chat_answer::AnswerTarget;
    use ralph_core::chat_thread::ThreadId;
    use std::path::Path;

    fn side() -> SessionKey {
        SessionKey::Thread(ThreadId::parse("side").unwrap())
    }

    fn open_sessions() -> Vec<(SessionKey, PathBuf)> {
        vec![
            (SessionKey::Main, PathBuf::from("main")),
            (side(), PathBuf::from("side")),
        ]
    }

    fn reach_of(action: Action) -> HeldReach {
        held_reach(&action, |_| Some(side()))
    }

    #[test]
    fn a_status_request_reshows_the_held_asks_of_every_session() {
        let reply = ServerMsg::Done {
            message: String::new(),
        };
        let reach = reach_of(Action::Status(None));
        assert_eq!(reached(reach, &reply, open_sessions()), open_sessions());
    }

    #[test]
    fn a_bar_request_reaches_nobody() {
        assert_eq!(reach_of(Action::Bar(None)), HeldReach::Nobody);
    }

    #[test]
    fn a_refused_send_reshows_the_held_asks_of_its_session() {
        let send = || Action::Send {
            thread: None,
            text: "hello".into(),
        };
        let refused = ServerMsg::Error {
            message: "busy".into(),
        };
        assert_eq!(
            reached(reach_of(send()), &refused, open_sessions()),
            [(side(), PathBuf::from("side"))]
        );
        assert_eq!(
            reached(reach_of(send()), &ServerMsg::TurnDone, open_sessions()),
            []
        );
    }

    #[test]
    fn hello_answer_and_cancel_reshow_nothing() {
        let answer = Answer {
            thread: None,
            target: AnswerTarget::Chat,
            request: "t".into(),
            option: "deny".into(),
        };
        for action in [
            Action::Hello(4),
            Action::Answer(answer),
            Action::Cancel(None),
        ] {
            assert_eq!(reach_of(action), HeldReach::Nobody);
        }
    }

    #[test]
    fn the_after_turn_effects_run_when_the_reply_cannot_be_written() {
        let mut ran = false;
        let gone = std::io::Error::from(std::io::ErrorKind::BrokenPipe);
        let ended = reply_then(Err(gone), || ran = true);
        assert!(ran);
        assert_eq!(
            ended.map_err(|e| e.kind()),
            Err(std::io::ErrorKind::BrokenPipe)
        );
    }

    #[test]
    fn a_reshown_ask_frame_names_chat_its_thread_and_its_label() {
        let content = BlockedContent {
            request_id: "t".into(),
            tool: "tool".into(),
            summary: "summary".into(),
            options: Vec::new(),
            pending: Vec::new(),
        };
        let ask = chat_ask(&side(), Path::new("absent"));
        let frame = serde_json::to_value(chat_frame(&ask, content.clone())).unwrap();
        assert_eq!(
            frame,
            serde_json::json!({
                "type": "blocked",
                "thread": "side",
                "label": "side",
                "worker": "@chat",
                "content": content,
            })
        );
    }
}
