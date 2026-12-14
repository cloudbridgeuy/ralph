use crate::worker::{WorkerId, WorkerIdError};
use std::fmt;

pub const CHAT_TARGET: &str = "@chat";
pub const ANSWER_USAGE: &str = "Usage: /answer <worker> <request> <option>";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerArgs {
    pub worker: String,
    pub request: String,
    pub option: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AnswerTarget {
    Chat,
    Worker(WorkerId),
}

impl AnswerTarget {
    pub fn parse(text: &str) -> Result<AnswerTarget, WorkerIdError> {
        if text == CHAT_TARGET {
            return Ok(AnswerTarget::Chat);
        }
        WorkerId::parse(text).map(AnswerTarget::Worker)
    }
}

impl fmt::Display for AnswerTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AnswerTarget::Chat => f.write_str(CHAT_TARGET),
            AnswerTarget::Worker(id) => id.fmt(f),
        }
    }
}

pub fn parse_answer_args(args: &str) -> Result<AnswerArgs, String> {
    let mut words = args.split_whitespace();
    match (words.next(), words.next(), words.next(), words.next()) {
        (Some(worker), Some(request), Some(option), None) => Ok(AnswerArgs {
            worker: worker.to_string(),
            request: request.to_string(),
            option: option.to_string(),
        }),
        _ => Err(ANSWER_USAGE.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_words_parse_and_anything_else_is_usage() {
        assert_eq!(
            parse_answer_args(" w1 per_1  once "),
            Ok(AnswerArgs {
                worker: "w1".into(),
                request: "per_1".into(),
                option: "once".into()
            })
        );
        for args in ["", "w1", "w1 per_1", "w1 per_1 once extra"] {
            assert_eq!(parse_answer_args(args), Err(ANSWER_USAGE.to_string()));
        }
    }

    #[test]
    fn at_chat_parses_as_the_chat_target() {
        assert_eq!(AnswerTarget::parse("@chat"), Ok(AnswerTarget::Chat));
    }

    #[test]
    fn a_dashed_id_parses_as_a_worker_target() {
        assert_eq!(
            AnswerTarget::parse("w-1"),
            Ok(AnswerTarget::Worker(WorkerId::parse("w-1").unwrap()))
        );
    }

    #[test]
    fn an_empty_target_is_the_empty_id_error() {
        assert_eq!(AnswerTarget::parse(""), Err(WorkerIdError::Empty));
    }

    #[test]
    fn the_chat_target_prints_as_at_chat() {
        assert_eq!(AnswerTarget::Chat.to_string(), "@chat");
    }
}
