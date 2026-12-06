use crate::chat_local::notice_record;
use crate::chat_memory::{trigger_entries, Entry, Role, Trigger};
use crate::worker::parse_pending_turn;
use serde::{Deserialize, Serialize};

pub const CUT_TURN_FILE: &str = "turn.json";

pub const NOTE: &str =
    "Turn cut off. Reply lost. Tools may have run: check before you repeat them.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CutTurn {
    pub trigger: Trigger,
    pub lines: Vec<String>,
    pub log_len: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Leftover {
    None,
    MarkerOnly,
    Known(CutTurn),
}

#[derive(Serialize, Deserialize)]
struct Stored {
    lines: Vec<String>,
    log_len: usize,
}

pub fn encode_cut_turn(cut: &CutTurn) -> serde_json::Result<String> {
    serde_json::to_string(&Stored {
        lines: cut.lines.clone(),
        log_len: cut.log_len,
    })
}

pub fn parse_leftover(marker: &str, stored: &[u8]) -> Leftover {
    match (parse_pending_turn(marker), serde_json::from_slice(stored)) {
        (None, _) => Leftover::None,
        (Some(_), Err(_)) => Leftover::MarkerOnly,
        (Some(trigger), Ok(Stored { lines, log_len })) => Leftover::Known(CutTurn {
            trigger,
            lines,
            log_len,
        }),
    }
}

pub fn cut_off_rows(left: &Leftover, log: &[Entry]) -> Vec<(Role, String)> {
    let note = (Role::User, notice_record(NOTE));
    let is = |entry: &Entry, row: &(Role, String)| entry.role == row.0 && entry.text == row.1;
    match left {
        Leftover::None => Vec::new(),
        Leftover::MarkerOnly if log.last().is_some_and(|last| is(last, &note)) => Vec::new(),
        Leftover::MarkerOnly => vec![note],
        Leftover::Known(cut) => {
            let since = log.get(cut.log_len..).unwrap_or_default();
            let settled = since
                .iter()
                .any(|entry| entry.role == Role::Assistant || is(entry, &note));
            if settled {
                return Vec::new();
            }
            trigger_entries(cut.trigger, &cut.lines)
                .into_iter()
                .filter(|row| !since.iter().any(|entry| is(entry, row)))
                .chain([note])
                .collect()
        }
    }
}

#[cfg(test)]
mod tests;
