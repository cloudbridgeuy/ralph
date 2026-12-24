use serde::{Deserialize, Serialize};
use similar::{DiffTag, TextDiff};
use std::collections::HashSet;
use std::num::NonZeroUsize;

const WRITER_LIMIT: usize = 64 * 1024;
const BUNDLE_LIMIT: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub before: String,
    pub after: String,
    pub files: Vec<SourceFile>,
    pub logs: Vec<TestLog>,
    pub brief: BriefNotice,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceFile {
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestLog {
    pub id: u32,
    pub name: String,
    pub outcome: TestOutcome,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TestOutcome {
    Passed,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BriefNotice {
    Used,
    Missing,
    Unsafe,
    UsedBeforeLoss,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Span {
    first: NonZeroUsize,
    lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Card {
    title: String,
    passage: String,
    path: String,
    hunk: NonZeroUsize,
    #[serde(deserialize_with = "required_option")]
    before: Option<Span>,
    #[serde(deserialize_with = "required_option")]
    after: Option<Span>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Unknown {
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum Tests {
    Unknown(Unknown),
    Observed(Vec<u32>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Conclusion {
    card: Card,
    now: String,
    tests: Tests,
    gap: String,
    risk: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Story {
    setup: Card,
    middle: Vec<Card>,
    conclusion: Conclusion,
}

#[derive(Debug, Clone)]
pub struct CheckedBundle {
    encoded: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    story: Story,
    evidence: Evidence,
}

fn required_option<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(deserializer)
}

#[derive(Debug)]
pub struct Rejection(pub String);

impl std::fmt::Display for Rejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Rejection {}

fn reject(message: impl Into<String>) -> Rejection {
    Rejection(message.into())
}

fn text_ok(text: &str) -> bool {
    !text.trim().is_empty() && !text.chars().any(char::is_control)
}

fn safe_path(path: &str) -> bool {
    text_ok(path)
        && !path.contains('\\')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn bounded(text: &str, limit: usize) -> bool {
    text_ok(text) && text.chars().count() <= limit
}

fn span_ok(span: &Option<Span>, source: &str, range: std::ops::Range<usize>) -> bool {
    match span {
        None => range.is_empty(),
        Some(span) => {
            let start = span.first.get() - 1;
            let Some(end) = start.checked_add(span.lines.len()) else {
                return false;
            };
            if span.lines.is_empty() || start < range.start || end > range.end {
                return false;
            }
            let lines: Vec<_> = source.split_inclusive('\n').collect();
            lines.get(start..end).is_some_and(|actual| {
                actual
                    .iter()
                    .zip(&span.lines)
                    .all(|(left, right)| *left == right)
            })
        }
    }
}

fn validate(story: &Story, evidence: &Evidence) -> Result<(), Rejection> {
    if !text_ok(&evidence.before) || !text_ok(&evidence.after) || evidence.files.is_empty() {
        return Err(reject("invalid evidence"));
    }
    let mut paths = HashSet::new();
    for file in &evidence.files {
        if !safe_path(&file.path)
            || !paths.insert(&file.path)
            || file.before == file.after
            || file.before.iter().chain(file.after.iter()).any(|s| {
                s.chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
            })
        {
            return Err(reject("invalid source file"));
        }
    }
    if !(3..=10).contains(&story.middle.len())
        || !bounded(&story.conclusion.now, 600)
        || !bounded(&story.conclusion.gap, 600)
        || !bounded(&story.conclusion.risk, 600)
    {
        return Err(reject("invalid story"));
    }
    let mut log_ids = HashSet::new();
    for log in &evidence.logs {
        if log.id == 0 || !log_ids.insert(log.id) || !bounded(&log.name, 600) {
            return Err(reject("invalid test evidence"));
        }
    }
    match &story.conclusion.tests {
        Tests::Unknown(Unknown::Unknown) => {}
        Tests::Observed(ids) if !ids.is_empty() && ids.iter().all(|id| log_ids.contains(id)) => {}
        _ => return Err(reject("invalid test evidence")),
    }
    let mut titles = HashSet::new();
    for (index, card) in std::iter::once(&story.setup)
        .chain(&story.middle)
        .chain(std::iter::once(&story.conclusion.card))
        .enumerate()
    {
        let invalid = || reject(format!("invalid card {}", index + 1));
        if !bounded(&card.title, 100) || !bounded(&card.passage, 600) || !titles.insert(&card.title)
        {
            return Err(invalid());
        }
        let file = evidence
            .files
            .iter()
            .find(|file| file.path == card.path)
            .ok_or_else(invalid)?;
        let before = file.before.as_deref().unwrap_or("");
        let after = file.after.as_deref().unwrap_or("");
        let diff = TextDiff::from_lines(before, after);
        let op = card
            .hunk
            .get()
            .checked_sub(1)
            .and_then(|hunk| {
                diff.ops()
                    .iter()
                    .filter(|op| op.tag() != DiffTag::Equal)
                    .nth(hunk)
            })
            .ok_or_else(invalid)?;
        if !span_ok(&card.before, before, op.old_range())
            || !span_ok(&card.after, after, op.new_range())
        {
            return Err(invalid());
        }
    }
    Ok(())
}

pub fn check(raw: &str, evidence: &Evidence) -> Result<CheckedBundle, Rejection> {
    if raw.len() > WRITER_LIMIT {
        return Err(reject("writer reply too large"));
    }
    let story: Story = serde_json::from_str(raw).map_err(|error| reject(error.to_string()))?;
    validate(&story, evidence)?;
    let wire = Wire {
        story,
        evidence: evidence.clone(),
    };
    let encoded = serde_json::to_string(&wire).map_err(|error| reject(error.to_string()))?;
    if encoded.len() > BUNDLE_LIMIT {
        return Err(reject("bundle too large"));
    }
    Ok(CheckedBundle { encoded })
}

impl CheckedBundle {
    pub fn encode(&self) -> String {
        self.encoded.clone()
    }

    pub fn decode(raw: &str) -> Result<Self, Rejection> {
        if raw.len() > BUNDLE_LIMIT {
            return Err(reject("bundle too large"));
        }
        let wire: Wire = serde_json::from_str(raw).map_err(|error| reject(error.to_string()))?;
        let story = serde_json::to_vec(&wire.story).map_err(|error| reject(error.to_string()))?;
        if story.len() > WRITER_LIMIT {
            return Err(reject("writer reply too large"));
        }
        validate(&wire.story, &wire.evidence)?;
        Ok(Self {
            encoded: raw.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests;
