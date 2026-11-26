use crate::chat_hold::{word_completion, HoldCompletion};
use crate::chat_nudge::blocked_refusal;
use crate::chat_status::{actionable_ids, Status, WorkerState};
use crate::chat_thread::refuse_thread_report;
use crate::worker::WorkerId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Direct {
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectLine {
    Message(Direct),
    Escaped(String),
}

pub fn parse_direct(line: &str) -> Option<DirectLine> {
    let rest = line.trim().strip_prefix('@')?;
    if rest.starts_with('@') {
        return Some(DirectLine::Escaped(rest.to_string()));
    }
    let id = rest
        .split(char::is_whitespace)
        .next()
        .filter(|id| !id.is_empty())?;
    Some(DirectLine::Message(Direct {
        id: id.to_string(),
        text: rest[id.len()..].trim().to_string(),
    }))
}

pub fn resolve_direct(
    direct: Direct,
    workers: &[WorkerState],
    blocked: impl Fn(&str) -> bool,
) -> Result<Direct, String> {
    let id = &direct.id;
    if direct.text.is_empty() {
        return Err(failure_line(id, "nothing to send; give text after the id."));
    }
    refuse_thread_report(id).map_err(|error| failure_line(id, &error))?;
    if WorkerId::parse(id).is_err() || !workers.iter().any(|worker| worker.id == *id) {
        return Err(failure_line(id, &unknown_worker(actionable_ids(workers))));
    }
    if blocked(id) {
        return Err(failure_line(id, &blocked_refusal(id)));
    }
    Ok(direct)
}

fn unknown_worker(mut present: Vec<String>) -> String {
    present.sort();
    let hint = "start the line with @@ to send a leading @ to the model.";
    match present.is_empty() {
        true => format!("no workers running; {hint}"),
        false => format!("no such worker; running: {}; {hint}", present.join(", ")),
    }
}

pub fn direct_completions(line: &str, cursor: usize, status: &Status) -> Option<HoldCompletion> {
    let typed = line.get(..cursor)?.trim_start().strip_prefix('@')?;
    if typed.starts_with('@') || typed.contains(char::is_whitespace) {
        return None;
    }
    let ids = actionable_ids(&status.workers).into_iter().collect();
    Some(word_completion(typed, cursor, ids))
}

pub fn memory_line(direct: &Direct, result: &str) -> String {
    format!("@{} {}\nResult: {result}", direct.id, direct.text)
}

pub fn failure_line(id: &str, error: &str) -> String {
    format!("@{id}: {error}")
}

#[cfg(test)]
mod tests;
