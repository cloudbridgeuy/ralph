use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use ralph_core::file_link::file_url;
use ralph_core::schedule::escape_controls;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Target(String);

impl Target {
    pub(super) fn parse(raw: &str) -> Option<Self> {
        if raw
            .chars()
            .any(|ch| unsafe_link_char(ch) || super::marker::MARKERS.contains(&ch))
        {
            return None;
        }
        let (base, fragment) = raw
            .split_once('#')
            .map_or((raw, None), |(a, b)| (a, Some(b)));
        let local_path = base.starts_with('/') && !base.starts_with("//");
        let mut url = if local_path {
            file_url(Path::new(base))
        } else {
            if raw.contains('\\') || !valid_escapes(raw) {
                return None;
            }
            let (scheme, rest) = base.split_once("://")?;
            if !["http", "https", "file"]
                .iter()
                .any(|s| scheme.eq_ignore_ascii_case(s))
            {
                return None;
            }
            let encoded = encode(base);
            let is_file = scheme.eq_ignore_ascii_case("file");
            if is_file && !rest.contains('/') {
                return None;
            }
            let local_file = is_file && rest.starts_with('/') && !rest.starts_with("//");
            if !local_file {
                let uri = encoded.parse::<ureq::http::Uri>().ok()?;
                if uri.host().is_none_or(str::is_empty)
                    || uri.authority().is_none_or(|a| {
                        let authority = a.as_str();
                        let port = authority
                            .rsplit_once(':')
                            .filter(|_| !authority.ends_with(']'));
                        port.is_some_and(|(_, p)| p.parse::<u16>().is_err())
                    })
                {
                    return None;
                }
            }
            encoded
        };
        if let Some(fragment) = fragment {
            url.push('#');
            let fragment = if local_path {
                fragment.replace('%', "%25")
            } else {
                fragment.to_string()
            };
            url.push_str(&encode(&fragment).replace('#', "%23"));
        }
        Some(Self(url))
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn valid_escapes(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.iter().enumerate().all(|(i, b)| {
        *b != b'%'
            || bytes.get(i + 1).is_some_and(u8::is_ascii_hexdigit)
                && bytes.get(i + 2).is_some_and(u8::is_ascii_hexdigit)
    })
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn unsafe_link_char(ch: char) -> bool {
    ch.is_control()
        || matches!(ch, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

fn push_escaped(ch: char, out: &mut String) {
    if ch == '\u{061c}' {
        out.extend(ch.escape_unicode());
    } else {
        out.push_str(&escape_controls(ch.encode_utf8(&mut [0; 4])));
    }
}

pub(super) fn push_safe(chars: &[char], out: &mut String) {
    for &ch in chars {
        if super::marker::MARKERS.contains(&ch) {
            continue;
        } else if ch != '\n' && ch != '\t' && ch.is_control() {
            push_escaped(ch, out);
        } else {
            out.push(ch);
        }
    }
}

pub(super) fn push_link_safe(chars: &[char], out: &mut String) {
    for &ch in chars {
        if super::marker::MARKERS.contains(&ch) {
            continue;
        } else if unsafe_link_char(ch) {
            push_escaped(ch, out);
        } else {
            out.push(ch);
        }
    }
}

use std::ops::Range;
use termimad::minimad::Compound;
use termimad::FmtComposite;

use super::link::{Destination, Marked};
use super::marker::{LABEL_END, LABEL_START, MARKERS};

pub(super) struct Span {
    bytes: Range<usize>,
    open: String,
    close: String,
}

pub(super) fn index_labels(marked: Marked, styled: bool) -> Option<(String, Vec<Span>)> {
    let mut text = String::with_capacity(marked.text.len());
    let mut spans = Vec::new();
    let mut decisions = marked.destinations.into_iter();
    let mut active = None;
    for ch in marked.text.chars() {
        if ch == LABEL_START {
            if active.is_some() {
                return None;
            }
            let decision = decisions.next()?;
            match decision {
                Destination::Visible => {
                    if styled {
                        text.push(ch);
                    }
                    active = Some(None);
                }
                Destination::Click(target) => active = Some(Some((text.len(), target))),
            }
        } else if ch == LABEL_END {
            match active.take()? {
                None => {
                    if styled {
                        text.push(ch);
                    }
                }
                Some((start, target)) => {
                    let mut hash = DefaultHasher::new();
                    target.0.hash(&mut hash);
                    let hash = hash.finish();
                    let label_start = if styled {
                        LABEL_START.to_string()
                    } else {
                        String::new()
                    };
                    let label_end = if styled {
                        format!("{LABEL_END}\x1b[39m")
                    } else {
                        String::new()
                    };
                    spans.push(Span {
                        bytes: start..text.len(),
                        open: format!(
                            "\x1b]8;id=ralph-{hash:x}-{:x};{}\x1b\\{label_start}",
                            spans.len(),
                            target
                        ),
                        close: format!("{label_end}\x1b]8;;\x1b\\"),
                    });
                }
            }
        } else if styled || !MARKERS.contains(&ch) {
            text.push(ch);
        }
    }
    if active.is_some() || decisions.next().is_some() {
        return None;
    }
    Some((text, spans))
}

fn switch_span<'s>(
    out: &mut Vec<Compound<'s>>,
    active: &mut Option<usize>,
    next: Option<usize>,
    spans: &'s [Span],
) {
    if *active == next {
        return;
    }
    if let Some(index) = active.take() {
        out.push(Compound::raw_str(&spans[index].close));
    }
    if let Some(index) = next {
        out.push(Compound::raw_str(&spans[index].open));
    }
    *active = next;
}

pub(super) fn decorate<'s>(line: &mut FmtComposite<'s>, source: &'s str, spans: &'s [Span]) {
    let mut out = Vec::new();
    let mut active = None;
    for compound in &line.compounds {
        if compound.src.is_empty() {
            continue;
        }
        let range = compound
            .src
            .as_ptr()
            .addr()
            .checked_sub(source.as_ptr().addr())
            .and_then(|start| {
                start
                    .checked_add(compound.src.len())
                    .filter(|&end| end <= source.len())
                    .map(|end| (start, end))
            });
        let Some((start, end)) = range else {
            switch_span(&mut out, &mut active, None, spans);
            out.push(compound.clone());
            continue;
        };
        let mut at = start;
        let first = spans.partition_point(|span| span.bytes.end <= start);
        for (index, span) in spans
            .iter()
            .enumerate()
            .skip(first)
            .take_while(|(_, span)| span.bytes.start < end)
        {
            let low = span.bytes.start.max(start);
            let high = span.bytes.end.min(end);
            if at < low {
                switch_span(&mut out, &mut active, None, spans);
                out.push(compound.sub(at - start, low - start));
            }
            switch_span(&mut out, &mut active, Some(index), spans);
            out.push(compound.sub(low - start, high - start));
            at = high;
        }
        if at < end {
            switch_span(&mut out, &mut active, None, spans);
            out.push(compound.sub(at - start, end - start));
        }
    }
    switch_span(&mut out, &mut active, None, spans);
    line.compounds = out;
}

pub(super) fn plain(source: &str, spans: &[Span], width: usize) -> String {
    let mut out = String::new();
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        let body = line.strip_suffix('\n').unwrap_or(line);
        let first = spans.partition_point(|span| span.bytes.end <= offset);
        if spans
            .get(first)
            .is_none_or(|span| span.bytes.start >= offset + body.len())
        {
            out.push_str(line);
            offset += line.len();
            continue;
        }
        let ranges = super::wrap::break_lines(body, width, width);
        for (i, range) in ranges.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            let mut at = offset + range.start;
            let end = offset + range.end;
            let first = spans.partition_point(|span| span.bytes.end <= at);
            for span in spans[first..]
                .iter()
                .take_while(|span| span.bytes.start < end)
            {
                let low = span.bytes.start.max(at);
                let high = span.bytes.end.min(end);
                if low >= high {
                    continue;
                }
                out.push_str(&source[at..low]);
                out.push_str(&span.open);
                out.push_str(&source[low..high]);
                out.push_str(&span.close);
                at = high;
            }
            out.push_str(&source[at..end]);
        }
        if line.ends_with('\n') {
            out.push('\n');
        }
        offset += line.len();
    }
    out
}

fn scan_prompt(text: &str, links: ralph_core::program_status::MarkdownLinks) -> Marked {
    let mut marked = Marked {
        text: String::new(),
        destinations: Vec::new(),
    };
    let mut prose = String::new();
    let mut fence = 0;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        let ticks = trimmed.bytes().take_while(|&byte| byte == b'`').count();
        if fence == 0 && ticks >= 3 {
            let part = super::link::scan_links(&prose, links);
            marked.text.push_str(&part.text);
            marked.destinations.extend(part.destinations);
            prose.clear();
            fence = ticks;
            push_safe(&line.chars().collect::<Vec<_>>(), &mut marked.text);
        } else if fence > 0 {
            push_safe(&line.chars().collect::<Vec<_>>(), &mut marked.text);
            if ticks >= fence && ticks == trimmed.len() {
                fence = 0;
            }
        } else {
            prose.push_str(line);
        }
    }
    let part = super::link::scan_links(&prose, links);
    marked.text.push_str(&part.text);
    marked.destinations.extend(part.destinations);
    marked
}

pub(crate) fn prompt_plain(
    text: &str,
    links: ralph_core::program_status::MarkdownLinks,
    width: usize,
) -> String {
    let marked = scan_prompt(text, links);
    index_labels(marked, false).map_or_else(
        || {
            let marked = scan_prompt(text, ralph_core::program_status::MarkdownLinks::Visible);
            marked
                .text
                .chars()
                .filter(|ch| !MARKERS.contains(ch))
                .collect()
        },
        |(source, spans)| plain(&source, &spans, super::wrap::wrap_width(width)),
    )
}

pub(crate) fn prompt_styled(
    skin: &termimad::MadSkin,
    text: &str,
    links: ralph_core::program_status::MarkdownLinks,
    width: usize,
) -> String {
    use ralph_core::program_status::MarkdownLinks;
    let marked = scan_prompt(text, links);
    let rendered = if links == MarkdownLinks::Rex {
        index_labels(marked, true).map_or_else(
            || {
                skin.text(&scan_prompt(text, MarkdownLinks::Visible).text, None)
                    .to_string()
            },
            |(source, spans)| {
                super::wrap::render_linked_prose(
                    skin,
                    &source,
                    super::wrap::wrap_width(width),
                    &spans,
                )
            },
        )
    } else {
        skin.text(&marked.text, None).to_string()
    };
    super::marker::paint_links(&rendered, &crate::markdown::Palette::default())
}
