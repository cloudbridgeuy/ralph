use super::saved::TourId;
use crate::chat_spec::Keyword;
use crate::worker::WorkerId;

pub const USAGE: &str =
    "Usage: /tour worker <id> | /tour list | /tour open <id> | /tour delete <id> --yes";

#[derive(Clone, Copy)]
pub enum Verb {
    Worker,
    List,
    Open,
    Delete,
}

impl Keyword for Verb {
    const ALL: &'static [Self] = &[Self::Worker, Self::List, Self::Open, Self::Delete];
    fn word(self) -> &'static str {
        match self {
            Self::Worker => "worker",
            Self::List => "list",
            Self::Open => "open",
            Self::Delete => "delete",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TourCommand {
    Worker(WorkerId),
    List,
    Open(TourId),
    Delete(TourId),
    Usage(Option<TourId>),
}

pub fn parse(args: &str) -> TourCommand {
    let mut words = args.split_whitespace();
    let verb = words.next().and_then(Verb::parse);
    let id = words.next();
    let flag = words.next();
    let parsed = match (verb, id, flag) {
        (Some(Verb::List), None, None) => Some(TourCommand::List),
        (Some(Verb::Worker), Some(value), None) => {
            WorkerId::parse(value).ok().map(TourCommand::Worker)
        }
        (Some(Verb::Open), Some(value), None) => TourId::parse(value).ok().map(TourCommand::Open),
        (Some(Verb::Delete), Some(value), Some("--yes")) if words.next().is_none() => {
            TourId::parse(value).ok().map(TourCommand::Delete)
        }
        (Some(Verb::Delete), Some(value), None) => {
            Some(TourCommand::Usage(TourId::parse(value).ok()))
        }
        _ => None,
    };
    parsed.unwrap_or(TourCommand::Usage(None))
}
