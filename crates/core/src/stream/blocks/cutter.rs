use std::sync::LazyLock;

use regex::Regex;

use crate::chunk::{is_fence_close, parse_fence_open};
use crate::directive::OPEN_TAG_RE;

const FENCE: &str = "```";
const TAG_START: &str = "<ralph-";

#[allow(
    clippy::expect_used,
    reason = "the unfinished tag regex is a fixed, valid pattern"
)]
static UNQUOTED_TAG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^<ralph-(?:\w+(?:\s+(?:t(?:o=?)?)?)?)?$")
        .expect("compile-time invariant: unfinished tag regex is valid")
});

#[derive(Debug, Default)]
enum Region {
    #[default]
    Prose,
    FenceOpening,
    Fence,
}

#[derive(Debug, Default)]
enum Tag {
    #[default]
    Absent,
    Unquoted(usize),
    Quoted(usize),
    QuoteEnded(usize),
    Open(usize, String),
}

impl Tag {
    fn start_mut(&mut self) -> Option<&mut usize> {
        match self {
            Tag::Absent => None,
            Tag::Unquoted(start)
            | Tag::Quoted(start)
            | Tag::QuoteEnded(start)
            | Tag::Open(start, _) => Some(start),
        }
    }
}

#[derive(Debug, Default)]
pub struct BlockCutter {
    held: String,
    line_start: usize,
    line_has_text: bool,
    after_blank_line: bool,
    region: Region,
    tag: Tag,
    waiting_cuts: Vec<usize>,
}

impl BlockCutter {
    pub fn push(&mut self, delta: &str) -> Vec<String> {
        let mut pieces = Vec::new();
        for ch in delta.chars() {
            self.held.push(ch);
            match self.region {
                Region::Prose => self.read_prose(ch, &mut pieces),
                Region::FenceOpening | Region::Fence if ch != '\n' => {}
                Region::FenceOpening => {
                    self.region = Region::Fence;
                    self.line_start = self.held.len();
                }
                Region::Fence if is_fence_close(&self.held[self.line_start..]) => {
                    pieces.push(std::mem::take(self).held);
                }
                Region::Fence => self.line_start = self.held.len(),
            }
        }
        pieces
    }

    pub fn finish(self) -> Option<String> {
        (!self.held.is_empty()).then_some(self.held)
    }

    fn read_prose(&mut self, ch: char, pieces: &mut Vec<String>) {
        if !self.line_has_text {
            let line = &self.held[self.line_start..];
            if parse_fence_open(line).is_some() {
                return self.open_fence(pieces);
            }
            self.line_has_text = !FENCE.starts_with(line.trim_start());
            if self.line_has_text && self.after_blank_line && self.has_text_before_line() {
                self.waiting_cuts.push(self.line_start);
            }
        }
        self.read_tag(self.held.len());
        self.release_cuts(pieces);
        if ch == '\n' {
            self.after_blank_line = !self.line_has_text;
            self.line_has_text = false;
            self.line_start = self.held.len();
        }
    }

    fn has_text_before_line(&self) -> bool {
        !self.held[..self.line_start].trim_start().is_empty()
    }

    fn open_fence(&mut self, pieces: &mut Vec<String>) {
        if !matches!(self.tag, Tag::Open(..)) {
            self.tag = Tag::Absent;
            self.release_cuts(pieces);
        }
        self.tag = Tag::Absent;
        self.waiting_cuts.clear();
        if self.has_text_before_line() {
            let before = &self.held[..self.line_start];
            let before = before.strip_suffix('\n').unwrap_or(before);
            let before = before.strip_suffix('\r').unwrap_or(before);
            self.cut_at(before.len(), pieces);
        }
        self.region = Region::FenceOpening;
    }

    fn read_tag(&mut self, end: usize) {
        let text = &self.held[..end];
        self.tag = match std::mem::take(&mut self.tag) {
            Tag::Absent if text.ends_with(TAG_START) => Tag::Unquoted(end - TAG_START.len()),
            Tag::Unquoted(start) if text.ends_with("=\"") => Tag::Quoted(start),
            Tag::Unquoted(start) if UNQUOTED_TAG_RE.is_match(&text[start..]) => {
                Tag::Unquoted(start)
            }
            Tag::Quoted(start) if text.ends_with('"') => Tag::QuoteEnded(start),
            Tag::Unquoted(start) | Tag::QuoteEnded(start) => {
                match OPEN_TAG_RE.captures(&text[start..]) {
                    Some(tag) => Tag::Open(start, format!("</ralph-{}>", &tag[1])),
                    None => return self.reread_tags(start + TAG_START.len() + 1, end),
                }
            }
            Tag::Open(start, close) if text.ends_with(&close) => {
                self.waiting_cuts.retain(|cut| *cut <= start);
                Tag::Absent
            }
            unchanged => unchanged,
        };
    }

    fn reread_tags(&mut self, from: usize, to: usize) {
        for end in from..=to {
            if self.held.is_char_boundary(end) {
                self.read_tag(end);
            }
        }
    }

    fn release_cuts(&mut self, pieces: &mut Vec<String>) {
        while let Some(cut) = self.waiting_cuts.first().copied() {
            if self.tag.start_mut().is_some_and(|start| *start < cut) {
                return;
            }
            self.waiting_cuts.remove(0);
            self.cut_at(cut, pieces);
        }
    }

    fn cut_at(&mut self, cut: usize, pieces: &mut Vec<String>) {
        pieces.push(self.held.drain(..cut).collect());
        self.line_start -= cut;
        self.waiting_cuts.iter_mut().for_each(|next| *next -= cut);
        if let Some(start) = self.tag.start_mut() {
            *start -= cut;
        }
    }
}

#[cfg(test)]
mod tests;
