pub mod command;
pub mod saved;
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WriterRange {
    first: usize,
    last: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WriterCard {
    title: String,
    passage: String,
    path: String,
    hunk: NonZeroUsize,
    #[serde(deserialize_with = "required_option")]
    before: Option<WriterRange>,
    #[serde(deserialize_with = "required_option")]
    after: Option<WriterRange>,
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
    Invalid(serde_json::Value),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Conclusion<C> {
    card: C,
    now: String,
    tests: Tests,
    gap: String,
    risk: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Story<C> {
    title: saved::Title,
    description: saved::Description,
    setup: C,
    middle: Vec<C>,
    conclusion: Conclusion<C>,
}

#[derive(Debug, Clone)]
pub struct CheckedBundle {
    encoded: String,
    title: saved::Title,
    description: saved::Description,
    files: Vec<SourceFile>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    story: Story<Card>,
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

fn safe_diagnostic(message: &str) -> String {
    message
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect()
}

fn prose_controls_ok(text: &str) -> bool {
    !text.chars().any(|c| c.is_control() && c != '\n')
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

fn checked_range(span: Option<&Span>) -> Result<Option<WriterRange>, Rejection> {
    span.map(|span| {
        let last = span
            .lines
            .len()
            .checked_sub(1)
            .and_then(|length| span.first.get().checked_add(length))
            .ok_or_else(|| reject("invalid checked range"))?;
        Ok(WriterRange {
            first: span.first.get(),
            last,
        })
    })
    .transpose()
}

#[derive(Clone, Copy)]
struct CardContext {
    index: usize,
    hunk: NonZeroUsize,
}

#[derive(Clone, Copy)]
enum Side {
    Before,
    After,
}

impl Side {
    fn name(self) -> &'static str {
        match self {
            Self::Before => "before",
            Self::After => "after",
        }
    }
}

fn hydrate_span(
    span: Option<WriterRange>,
    source: &str,
    change: std::ops::Range<usize>,
    side: Side,
    card: CardContext,
) -> Result<Option<Span>, Rejection> {
    let CardContext { index, hunk } = card;
    let side = side.name();
    let Some(span) = span else {
        return if change.is_empty() {
            Ok(None)
        } else {
            Err(reject(format!(
                "card {index}: {side} is null for a nonempty change"
            )))
        };
    };
    if change.is_empty() {
        return Err(reject(format!(
            "card {index}: {side} range supplied for an empty change"
        )));
    }
    if span.first > span.last {
        return Err(reject(format!(
            "card {index}: {side} lines {}-{} are reversed",
            span.first, span.last
        )));
    }
    if span.first == 0 || span.first - 1 < change.start || span.last > change.end {
        return Err(reject(format!(
            "card {index}: {side} lines {}-{} are outside change {hunk} ({}-{})",
            span.first,
            span.last,
            change.start + 1,
            change.end
        )));
    }
    let lines: Vec<_> = source.split_inclusive('\n').collect();
    let selected = lines
        .get(span.first - 1..span.last)
        .ok_or_else(|| reject(format!("card {index}: invalid {side} range")))?;
    let first = NonZeroUsize::new(span.first)
        .ok_or_else(|| reject(format!("card {index}: invalid {side} range")))?;
    Ok(Some(Span {
        first,
        lines: selected.iter().map(|line| (*line).to_owned()).collect(),
    }))
}

fn hydrate(
    card: WriterCard,
    evidence: &Evidence,
    titles: &mut HashSet<String>,
    index: usize,
) -> Result<Card, Rejection> {
    for (name, text, limit) in [("title", &card.title, 100), ("passage", &card.passage, 600)] {
        if text.trim().is_empty() {
            return Err(reject(format!(
                "card {index}: {name} is empty (limit {limit} characters)"
            )));
        }
        if !prose_controls_ok(text) || (name == "title" && text.contains('\n')) {
            return Err(reject(format!(
                "card {index}: {name} contains control characters"
            )));
        }
        if text.chars().count() > limit {
            return Err(reject(format!(
                "card {index}: {name} exceeds {limit} characters"
            )));
        }
    }
    if !titles.insert(card.title.clone()) {
        return Err(reject(format!("card {index}: duplicate title")));
    }
    let file = evidence
        .files
        .iter()
        .find(|file| file.path == card.path)
        .ok_or_else(|| reject(format!("card {index}: unknown path")))?;
    let before = file.before.as_deref().unwrap_or("");
    let after = file.after.as_deref().unwrap_or("");
    let diff = TextDiff::from_lines(before, after);
    let op = diff
        .ops()
        .iter()
        .filter(|op| op.tag() != DiffTag::Equal)
        .nth(card.hunk.get() - 1)
        .ok_or_else(|| reject(format!("card {index}: unknown change {}", card.hunk)))?;
    let context = CardContext {
        index,
        hunk: card.hunk,
    };
    let before = hydrate_span(card.before, before, op.old_range(), Side::Before, context)?;
    let after = hydrate_span(card.after, after, op.new_range(), Side::After, context)?;
    Ok(Card {
        title: card.title,
        passage: card.passage,
        path: card.path,
        hunk: card.hunk,
        before,
        after,
    })
}

fn validate_metadata<C>(story: &Story<C>, evidence: &Evidence) -> Result<(), Rejection> {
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
    if !(3..=10).contains(&story.middle.len()) {
        return Err(reject(format!(
            "expected 3-10 middle cards, got {}",
            story.middle.len()
        )));
    }
    let index = story.middle.len() + 2;
    for (name, text) in [
        ("now", &story.conclusion.now),
        ("gap", &story.conclusion.gap),
        ("risk", &story.conclusion.risk),
    ] {
        if text.trim().is_empty() || !prose_controls_ok(text) || text.chars().count() > 600 {
            return Err(reject(format!(
                "card {index}: invalid {name} (limit 600 characters)"
            )));
        }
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
        _ => return Err(reject(format!("card {index}: invalid tests"))),
    }
    Ok(())
}

fn validate_cards(story: &Story<Card>, evidence: &Evidence) -> Result<(), Rejection> {
    let mut titles = HashSet::new();
    for (index, card) in std::iter::once(&story.setup)
        .chain(&story.middle)
        .chain(std::iter::once(&story.conclusion.card))
        .enumerate()
    {
        let writer = WriterCard {
            title: card.title.clone(),
            passage: card.passage.clone(),
            path: card.path.clone(),
            hunk: card.hunk,
            before: checked_range(card.before.as_ref())
                .map_err(|_| reject(format!("card {}: invalid before range", index + 1)))?,
            after: checked_range(card.after.as_ref())
                .map_err(|_| reject(format!("card {}: invalid after range", index + 1)))?,
        };
        let hydrated = hydrate(writer, evidence, &mut titles, index + 1)?;
        if card.before != hydrated.before || card.after != hydrated.after {
            return Err(reject(format!(
                "card {}: quoted lines do not match evidence",
                index + 1
            )));
        }
    }
    Ok(())
}

pub fn check(raw: &str, evidence: &Evidence) -> Result<CheckedBundle, Rejection> {
    if raw.len() > WRITER_LIMIT {
        return Err(reject("writer reply too large"));
    }
    let writer: Story<WriterCard> = serde_json::from_str(raw).map_err(|error| {
        let reason = serde_json::from_str::<Story<serde_json::Value>>(raw)
            .ok()
            .and_then(|story| {
                std::iter::once(story.setup)
                    .chain(story.middle)
                    .chain(std::iter::once(story.conclusion.card))
                    .enumerate()
                    .find_map(|(index, card)| {
                        serde_json::from_value::<WriterCard>(card)
                            .err()
                            .map(|error| format!("card {}: {error}", index + 1))
                    })
            })
            .unwrap_or_else(|| error.to_string());
        reject(safe_diagnostic(&reason))
    })?;
    validate_metadata(&writer, evidence)?;
    let mut titles = HashSet::new();
    let setup = hydrate(writer.setup, evidence, &mut titles, 1)?;
    let middle = writer
        .middle
        .into_iter()
        .enumerate()
        .map(|(index, card)| hydrate(card, evidence, &mut titles, index + 2))
        .collect::<Result<Vec<_>, _>>()?;
    let conclusion = Conclusion {
        card: hydrate(
            writer.conclusion.card,
            evidence,
            &mut titles,
            middle.len() + 2,
        )?,
        now: writer.conclusion.now,
        tests: writer.conclusion.tests,
        gap: writer.conclusion.gap,
        risk: writer.conclusion.risk,
    };
    let story = Story {
        title: writer.title,
        description: writer.description,
        setup,
        middle,
        conclusion,
    };
    let wire = Wire {
        story,
        evidence: evidence.clone(),
    };
    let encoded = serde_json::to_string(&wire).map_err(|error| reject(error.to_string()))?;
    if encoded.len() > BUNDLE_LIMIT {
        return Err(reject("bundle too large"));
    }
    Ok(CheckedBundle::from_wire(encoded, wire))
}

impl CheckedBundle {
    fn from_wire(encoded: String, wire: Wire) -> Self {
        Self {
            encoded,
            title: wire.story.title,
            description: wire.story.description,
            files: wire.evidence.files,
        }
    }

    pub fn encode(&self) -> String {
        self.encoded.clone()
    }

    pub fn decode(raw: &str) -> Result<Self, Rejection> {
        if raw.len() > BUNDLE_LIMIT {
            return Err(reject("bundle too large"));
        }
        let wire: Wire = serde_json::from_str(raw).map_err(|_| reject("invalid bundle"))?;
        validate_metadata(&wire.story, &wire.evidence)?;
        validate_cards(&wire.story, &wire.evidence)?;
        Ok(Self::from_wire(raw.to_owned(), wire))
    }
}

#[cfg(test)]
mod tests;
