use regex::Regex;
use unicode_width::UnicodeWidthStr;

use self::call::one_line;
pub use self::call::{MemoryCall, MemoryTool};
use self::rows::{parse, Found, Row};
use crate::workers_view::cut;

mod call;
mod rows;

const MAX_ROWS: usize = 3;
const INDENT: &str = "    ";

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

pub fn result_lines(
    call: &MemoryCall,
    is_error: bool,
    content: Option<&str>,
    width: usize,
) -> Vec<Vec<Span>> {
    let content = content.unwrap_or_default();
    if is_error {
        let error = span(Ink::Error, format!("Error: {}", one_line(content)));
        return vec![cut_line(headed(call, error, width), width)];
    }
    let found = parse(call, content);
    let (count, rows, hidden) = if found.rows.is_empty() {
        unparsed(content)
    } else {
        let hidden = more(found.total.saturating_sub(MAX_ROWS), found.open_ended);
        (
            count_label(call, &found),
            row_spans(call, &found.rows, width),
            hidden,
        )
    };
    let mut lines = vec![headed(call, span(Ink::Dim, count), width)];
    if lines[0].iter().all(|s| s.text.trim().is_empty()) {
        lines.clear();
    }
    lines.extend(rows);
    lines.extend(hidden.map(|text| vec![span(Ink::Dim, format!("{INDENT}{text}"))]));
    lines
        .into_iter()
        .map(|line| cut_line(line, width))
        .collect()
}

fn headed(call: &MemoryCall, tail: Span, width: usize) -> Vec<Span> {
    if !call.apart {
        return vec![span(Ink::Plain, INDENT), tail];
    }
    let room = width.saturating_sub(INDENT.len() + 2 + tail.text.width());
    let mut line = vec![span(Ink::Plain, INDENT)];
    line.extend(call_line(call, room.max(call.tool.title().len())));
    line.push(span(Ink::Plain, "  "));
    line.push(tail);
    line
}

fn more(count: usize, open_ended: bool) -> Option<String> {
    let plus = if open_ended { "+" } else { "" };
    (count > 0).then(|| format!("… {count}{plus} more"))
}

fn count_label(call: &MemoryCall, found: &Found) -> String {
    let (one, many) = match call.tool {
        MemoryTool::Recall | MemoryTool::Search => ("hit", "hits"),
        MemoryTool::Zoom if !call.zooms_on_one_message() => ("half", "halves"),
        MemoryTool::Zoom | MemoryTool::Read => ("message", "messages"),
    };
    let plus = if found.open_ended { "+" } else { "" };
    let noun = if found.total == 1 && !found.open_ended {
        one
    } else {
        many
    };
    format!("{}{plus} {noun}", found.total)
}

fn unparsed(content: &str) -> (String, Vec<Vec<Span>>, Option<String>) {
    if content.starts_with("no hits for ") || content.starts_with("no entries tagged ") {
        return ("no hits".to_string(), Vec::new(), None);
    }
    let texts: Vec<String> = content
        .lines()
        .map(one_line)
        .filter(|line| !line.is_empty())
        .collect();
    if texts.is_empty() {
        return ("(no output)".to_string(), Vec::new(), None);
    }
    let rows = texts
        .iter()
        .take(MAX_ROWS)
        .map(|text| vec![span(Ink::Plain, format!("{INDENT}{text}"))])
        .collect();
    (
        String::new(),
        rows,
        more(texts.len().saturating_sub(MAX_ROWS), false),
    )
}

fn row_spans(call: &MemoryCall, rows: &[Row], width: usize) -> Vec<Vec<Span>> {
    let shown = &rows[..rows.len().min(MAX_ROWS)];
    let widest = |field: fn(&Row) -> &str| {
        shown
            .iter()
            .map(|row| field(row).width())
            .max()
            .unwrap_or(0)
    };
    let (ids, roles, dates) = (
        widest(|row| &row.id),
        widest(|row| &row.role),
        widest(|row| &row.date),
    );
    let padded = |text: &str, size: usize| match size {
        0 => String::new(),
        _ => format!("{text:<size$}  "),
    };
    let matcher = call.matcher();
    shown
        .iter()
        .map(|row| {
            let id = padded(&row.id, ids);
            let about = padded(&row.role, roles) + &padded(&row.date, dates);
            let room = width.saturating_sub(INDENT.len() + id.width() + about.width());
            let mut line = vec![
                span(Ink::Plain, INDENT),
                span(Ink::Id, id),
                span(Ink::Dim, about),
            ];
            line.extend(body_spans(&row.body, matcher.as_ref(), room));
            line
        })
        .collect()
}

fn body_spans(body: &str, matcher: Option<&Regex>, room: usize) -> Vec<Span> {
    let matches: Vec<_> = matcher
        .map(|re| re.find_iter(body).filter(|m| !m.is_empty()).collect())
        .unwrap_or_default();
    let mut spans = Vec::new();
    let mut at = 0;
    if let Some(first) = matches.first() {
        if body.width() > room && body[..first.end()].width() >= room {
            at = body[..first.start()]
                .char_indices()
                .rev()
                .nth(room / 4)
                .map_or(0, |(start, _)| start);
            spans.push(span(Ink::Plain, "…"));
        }
    }
    for found in matches {
        spans.push(span(Ink::Plain, &body[at..found.start()]));
        spans.push(span(Ink::Match, found.as_str()));
        at = found.end();
    }
    spans.push(span(Ink::Plain, &body[at..]));
    spans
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
