#![expect(dead_code, reason = "called in the commit that watches turns")]

use super::RemoteSession;
use ralph_core::cancel::CancelToken;
use ralph_core::worker::BlockedContent;
use std::error::Error;

#[derive(Debug, PartialEq, Eq)]
enum Watched {
    Nothing,
    Played,
    Stopped,
    Dropped,
}

struct Person<'a> {
    cancel: &'a CancelToken,
    say: &'a mut dyn FnMut(&str),
    prompt: &'a mut dyn FnMut(&BlockedContent),
}

pub(super) fn first_id() -> u64 {
    2
}

impl RemoteSession {
    fn follow(
        &self,
        _request: Option<u64>,
        _person: &mut Person,
    ) -> Result<Watched, Box<dyn Error>> {
        Ok(Watched::Nothing)
    }
}

#[cfg(test)]
mod tests;
