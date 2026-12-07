use super::{deliver, Departure, RemoteSession};
use std::error::Error;

pub(super) fn converse(
    remote: &RemoteSession,
    line: String,
) -> Result<Option<Departure>, Box<dyn Error>> {
    deliver(remote, &line)
}
