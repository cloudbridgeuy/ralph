use crate::chat_hold::{command_args, word_completion, HoldCompletion};
use crate::chat_status::{actionable_ids, Status, WorkerState};
use crate::chat_thread::refuse_thread_report;

const NUDGE: &str = "/nudge";
const NUDGE_USAGE: &str = "Usage: /nudge <id> [text]";
pub const PROGRESS_REQUEST: &str =
    "Nudge: reply with one line of progress (current step, blocker), then keep going on the same plan.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NudgeCommand {
    Send { id: String, text: String },
    Bare,
}

pub fn parse_nudge_args(args: &str) -> NudgeCommand {
    let args = args.trim();
    let Some(id) = args.split_whitespace().next() else {
        return NudgeCommand::Bare;
    };
    let text = match args[id.len()..].trim() {
        "" => PROGRESS_REQUEST,
        text => text,
    };
    NudgeCommand::Send {
        id: id.to_string(),
        text: text.to_string(),
    }
}

pub fn resolve_nudge(
    command: NudgeCommand,
    workers: &[WorkerState],
    blocked: impl Fn(&str) -> bool,
) -> Result<(String, String), String> {
    let (id, text) = match command {
        NudgeCommand::Send { id, text } => (id, text),
        NudgeCommand::Bare => match actionable_ids(workers).as_mut_slice() {
            [] => return Err(format!("{NUDGE}: no workers running")),
            [id] => (id.clone(), PROGRESS_REQUEST.to_string()),
            ids => {
                ids.sort();
                return Err(format!("{NUDGE_USAGE}; running: {}", ids.join(", ")));
            }
        },
    };
    refuse_thread_report(&id)?;
    if blocked(&id) {
        return Err(failure_line(&blocked_refusal(&id)));
    }
    Ok((id, text))
}

pub fn nudge_completions(line: &str, cursor: usize, status: &Status) -> Option<HoldCompletion> {
    let args = command_args(line, cursor, NUDGE)?;
    if args.trim_start().contains(char::is_whitespace) {
        return None;
    }
    let ids = actionable_ids(&status.workers).into_iter().collect();
    Some(word_completion(args, cursor, ids))
}

pub fn blocked_refusal(id: &str) -> String {
    format!("worker {id} waits on a permission request; answer it by request id.")
}

pub fn failure_line(error: &str) -> String {
    format!("{NUDGE}: {error}")
}

#[cfg(test)]
mod tests;
