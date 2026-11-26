use crate::chat_hold::{offered_hold_targets, HoldFilter};
use crate::chat_recap::next_step;
use crate::chat_send_it::is_run_end_line;
use crate::chat_status::Status;
use serde::Serialize;

pub const SUGGESTION_MAX_CHARS: usize = 200;

fn checked(raw: &str) -> Result<String, String> {
    let text = raw.trim();
    let length = text.chars().count();
    if text.is_empty() {
        Err("Suggested reply is empty. Pass the exact words the user would type.".to_string())
    } else if text
        .chars()
        .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
    {
        Err(
            "Suggested reply has a line break or control character. Pass one line of plain text."
                .to_string(),
        )
    } else if length > SUGGESTION_MAX_CHARS {
        Err(format!(
            "Suggested reply is {length} characters; the limit is {SUGGESTION_MAX_CHARS}. Shorten it."
        ))
    } else {
        Ok(text.to_string())
    }
}

fn unquoted(text: &str) -> &str {
    ['"', '`']
        .iter()
        .find_map(|quote| text.strip_prefix(*quote)?.strip_suffix(*quote))
        .unwrap_or(text)
}

pub fn from_reply(reply: &str) -> Option<String> {
    checked(unquoted(next_step(reply)?)).ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prefill {
    Draft(String),
    Suggestion(String),
}

fn prefill(replied: bool, draft: Option<String>, suggestion: Option<String>) -> Option<Prefill> {
    match draft {
        Some(draft) => Some(Prefill::Draft(draft)),
        None => suggestion
            .filter(|line| replied || is_run_end_line(line))
            .map(Prefill::Suggestion),
    }
}

pub fn driven_fill(buffer: &str, driven: Option<&str>) -> Option<String> {
    let draft = (!buffer.is_empty()).then(|| buffer.to_string());
    match prefill(false, draft, driven.map(str::to_string)) {
        Some(Prefill::Suggestion(line)) => Some(line),
        Some(Prefill::Draft(_)) | None => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Suggestion {
    Open(String),
    PrefillOnly(String),
}

impl Suggestion {
    pub fn text(&self) -> &str {
        match self {
            Suggestion::Open(text) | Suggestion::PrefillOnly(text) => text,
        }
    }
}

#[derive(Debug)]
pub struct TurnEnd<'a> {
    pub auto_hold: bool,
    pub replied: bool,
    pub draft: Option<String>,
    pub suggestion: Option<Suggestion>,
    pub status: &'a Status,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    Hold(HoldFilter),
    Prefill(Prefill),
    Nothing,
}

fn auto_hold_target(suggestion: &str, status: &Status) -> Option<HoldFilter> {
    let filter = HoldFilter::parse(suggestion.strip_prefix("/hold")?)?;
    let targets = offered_hold_targets(status);
    let listed = match &filter {
        HoldFilter::Any => !targets.is_empty(),
        HoldFilter::Source(source) => targets.contains(source),
        HoldFilter::Set(sources) => sources.iter().all(|source| targets.contains(source)),
    };
    (listed && filter.render() == suggestion).then_some(filter)
}

pub fn turn_end(end: TurnEnd) -> Next {
    let hold = end
        .suggestion
        .as_ref()
        .filter(|_| end.auto_hold && end.replied && end.draft.is_none())
        .and_then(|suggestion| match suggestion {
            Suggestion::Open(text) => auto_hold_target(text, end.status),
            Suggestion::PrefillOnly(_) => None,
        });
    if let Some(filter) = hold {
        return Next::Hold(filter);
    }
    let text = end
        .suggestion
        .map(|suggestion| suggestion.text().to_string());
    match prefill(end.replied, end.draft, text) {
        Some(fill) => Next::Prefill(fill),
        None => Next::Nothing,
    }
}

pub fn untouched(suggestion: &str, buffer: &str) -> bool {
    suggestion == buffer
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Accepted,
    Extended,
    Discarded,
    Held,
}

pub fn outcome(suggestion: &str, sent: &str) -> Outcome {
    let sent = sent.trim();
    if sent == suggestion {
        Outcome::Accepted
    } else if sent.starts_with(suggestion) {
        Outcome::Extended
    } else {
        Outcome::Discarded
    }
}

#[derive(Debug, Serialize)]
pub struct SuggestionRecord {
    pub ts: String,
    pub run: String,
    pub turn: u64,
    pub outcome: Outcome,
    pub suggestion: String,
    pub sent: String,
}

pub fn auto_hold_notice(filter: &HoldFilter) -> String {
    format!("auto-hold: {} · Ctrl-Q to type", filter.label())
}

impl SuggestionRecord {
    pub fn held(ts: String, run: &str, turn: u64, suggestion: &str) -> Self {
        Self {
            outcome: Outcome::Held,
            ..Self::new(ts, run, turn, suggestion, suggestion)
        }
    }

    pub fn new(ts: String, run: &str, turn: u64, suggestion: &str, sent: &str) -> Self {
        let sent = sent.trim();
        Self {
            ts,
            run: run.to_string(),
            turn,
            outcome: outcome(suggestion, sent),
            suggestion: suggestion.to_string(),
            sent: sent.to_string(),
        }
    }
}

#[cfg(test)]
mod tests;
