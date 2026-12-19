use super::idle::lock;
use super::permission::confirm_always;
use super::RemoteSession;
use ralph_core::chat_answer::{AnswerArgs, AnswerTarget};
use ralph_core::chat_thread::{ThreadId, ThreadLabel, ThreadRef};
use ralph_core::worker::{missing_from_options, Choice, Classes, WorkerId, ALLOW_ALWAYS};
use ralph_server::chat::serve_proto::HeardBlockedMap;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Shown {
    pub(super) blocked: HeardBlockedMap,
    pub(super) labels: BTreeMap<ThreadId, ThreadLabel>,
    pub(super) settled: Option<WorkerId>,
}

#[derive(Debug, PartialEq, Eq)]
enum KeyLine {
    Text,
    Send { args: AnswerArgs, missing: Classes },
    Notice(String),
}

impl Shown {
    fn is_here(&self, thread: Option<&ThreadId>, attached: Option<&ThreadRef>) -> bool {
        match (thread, attached) {
            (None, None) => true,
            (Some(id), Some(typed)) => {
                *typed == ThreadRef::of(id) || self.labels.get(id) == Some(&typed.to_label())
            }
            _ => false,
        }
    }
}

fn decide(choice: Choice, shown: &Shown, attached: Option<&ThreadRef>) -> KeyLine {
    let mut lines = Vec::new();
    let mut ready = None;
    for ((thread, target), content) in &shown.blocked {
        let AnswerTarget::Worker(worker) = target else {
            continue;
        };
        let offered: Vec<&str> = content
            .options
            .iter()
            .map(|o| o.option_id.as_str())
            .collect();
        let is_offered = offered.contains(&choice.option_id());
        let option = match is_offered {
            true => choice.option_id().to_string(),
            false => offered.join("|"),
        };
        let line = format!("/answer {worker} {} {option}", content.request_id);
        if !shown.is_here(thread.as_ref(), attached) {
            let switch = thread.as_ref().map(|id| format!("switch {id}"));
            let place = switch.as_deref().unwrap_or("main");
            lines.push(format!("/thread {place}, then {line}"));
            continue;
        }
        if is_offered {
            ready = Some((
                AnswerArgs {
                    worker: worker.to_string(),
                    request: content.request_id.clone(),
                    option: choice.option_id().to_string(),
                },
                missing_from_options(&content.options),
            ));
        }
        lines.push(line);
    }
    match (lines.len(), ready, &shown.settled) {
        (0, _, None) => KeyLine::Text,
        (0, _, Some(worker)) => {
            KeyLine::Notice(format!("the request of {worker} is settled, not sent"))
        }
        (1, Some((args, missing)), _) => KeyLine::Send { args, missing },
        _ => KeyLine::Notice(format!("not sent, answer with:\n{}", lines.join("\n"))),
    }
}

pub(super) fn takes(remote: &RemoteSession, line: &str) -> bool {
    let key = {
        let shown = &mut lock(&remote.stream).shown;
        let attached = remote.attached.borrow();
        let key = Choice::from_key(line).map(|choice| decide(choice, shown, attached.as_ref()));
        shown.settled = None;
        key
    };
    match key {
        None | Some(KeyLine::Text) => return false,
        Some(KeyLine::Notice(notice)) => remote.printer.line(&notice),
        Some(KeyLine::Send { args, missing }) => {
            if args.option == ALLOW_ALWAYS
                && missing != Classes::default()
                && !confirm_always(missing)
            {
                remote.printer.line(&"Cancelled.");
                return true;
            }
            match remote.answer(args) {
                Ok(Some(message)) => remote.printer.line(&message),
                Ok(None) => {}
                Err(error) => remote.printer.line(&error),
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_answer::CHAT_TARGET;
    use ralph_core::worker::BlockedContent;

    fn shown(blocks: &[(Option<&str>, &str)]) -> Shown {
        let content: BlockedContent = serde_json::from_value(serde_json::json!({
            "request_id": "r1", "tool": "Bash", "summary": "ls",
            "options": [{"optionId": "allow_once", "name": "", "kind": ""}]
        }))
        .unwrap();
        let key = |thread: &str| ThreadId::parse(thread).unwrap();
        let target = |worker: &str| {
            if worker == CHAT_TARGET {
                AnswerTarget::Chat
            } else {
                AnswerTarget::Worker(WorkerId::parse(worker).unwrap())
            }
        };
        Shown {
            blocked: (blocks.iter())
                .map(|(thread, worker)| ((thread.map(key), target(worker)), content.clone()))
                .collect(),
            labels: BTreeMap::from([(key("t2"), ThreadLabel::parse("side").unwrap())]),
            settled: None,
        }
    }

    fn sends(shown: &Shown, attached: Option<&str>) -> bool {
        let attached = attached.map(|name| ThreadRef::parse(name).unwrap());
        let key = decide(Choice::AllowOnce, shown, attached.as_ref());
        matches!(
            key,
            KeyLine::Send { args, .. }
                if args.worker == "w1" && args.request == "r1" && args.option == "allow_once"
        )
    }

    #[test]
    fn only_the_one_request_of_the_attached_session_sends_directly() {
        let (main, side) = (shown(&[(None, "w1")]), shown(&[(Some("t2"), "w1")]));
        assert!(sends(&main, None));
        assert!(sends(&side, Some("t2")) && sends(&side, Some("side")));
        assert!(!sends(&main, Some("side")) && !sends(&side, Some("t3")));
        assert!(!sends(&shown(&[(None, "w1"), (Some("t2"), "w1")]), None));
        let elsewhere = "not sent, answer with:\n/thread switch t2, then /answer w1 r1 allow_once";
        let key = decide(Choice::AllowOnce, &side, None);
        assert_eq!(key, KeyLine::Notice(elsewhere.into()));
    }

    #[test]
    fn a_chat_ask_is_never_counted() {
        let alone = decide(Choice::AllowOnce, &shown(&[(None, CHAT_TARGET)]), None);
        assert_eq!(alone, KeyLine::Text);
        assert!(sends(&shown(&[(None, CHAT_TARGET), (None, "w1")]), None));
    }

    #[test]
    fn remote_one_key_sends_answer_directly_without_prefill() {
        let key = decide(Choice::AllowOnce, &shown(&[(None, "w1")]), None);
        assert_eq!(
            key,
            KeyLine::Send {
                args: AnswerArgs {
                    worker: "w1".into(),
                    request: "r1".into(),
                    option: "allow_once".into(),
                },
                missing: Classes::default(),
            }
        );
    }

    #[test]
    fn an_option_not_offered_lists_the_real_options() {
        let key = decide(Choice::AllowAlways, &shown(&[(None, "w1")]), None);
        let listed = "not sent, answer with:\n/answer w1 r1 allow_once";
        assert_eq!(key, KeyLine::Notice(listed.into()));
    }
}
