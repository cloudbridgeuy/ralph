use unicode_width::UnicodeWidthStr;

pub use self::call::{MemoryCall, MemoryTool};
use crate::workers_view::cut;

mod call;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    Tool,
    Args,
    Id,
    Dim,
    Match,
    Error,
    Plain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub ink: Ink,
    pub text: String,
}

fn span(ink: Ink, text: impl Into<String>) -> Span {
    Span {
        ink,
        text: text.into(),
    }
}

pub fn call_line(call: &MemoryCall, width: usize) -> Vec<Span> {
    let mut line = vec![span(Ink::Tool, format!("{:<8}", call.tool.title()))];
    line.extend(call.query_spans());
    cut_line(line, width)
}

fn cut_line(line: Vec<Span>, width: usize) -> Vec<Span> {
    let mut left = width;
    let mut out = Vec::new();
    let mut spans = line
        .into_iter()
        .filter(|span| !span.text.is_empty())
        .peekable();
    while let Some(next) = spans.next() {
        let size = next.text.width();
        if size < left || (size == left && spans.peek().is_none()) {
            left -= size;
            out.push(next);
            continue;
        }
        out.push(span(next.ink, cut(&format!("{} ", next.text), left)));
        break;
    }
    out
}

#[cfg(test)]
mod tests;
