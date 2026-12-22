use crate::chat_status::truncate_to_width;
use crate::code_frame::Columns;
use crate::status_mode::Mode;
use unicode_width::UnicodeWidthStr;

const LEAD: &str = "―― ";
const RULE: &str = "―";
const END: &str = "――";
const MIN_RULED: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pill {
    Mode(Mode),
    Ask,
}

impl Pill {
    pub fn label(self) -> &'static str {
        match self {
            Self::Mode(mode) => mode.label(),
            Self::Ask => "ASK",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Dim,
    Title,
    Done,
    Attention,
    Blocked,
    Active,
    Pill(Pill),
    Warning,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub text: String,
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line(pub Vec<Part>);

impl Line {
    pub fn plain(&self) -> String {
        self.0.iter().map(|part| part.text.as_str()).collect()
    }
}

pub struct RuleHeader<'a> {
    pub title: &'a str,
    pub origin: Option<&'a str>,
    pub tail: Option<&'a str>,
}

pub fn rule_header(header: &RuleHeader<'_>, width: Columns) -> Line {
    let width = usize::from(width.0);
    let RuleHeader {
        title,
        origin,
        tail,
    } = *header;
    if width < MIN_RULED {
        return Line(vec![part(Tone::Title, clipped(title, width))]);
    }
    let fitted = [(origin, tail), (origin, None), (None, None)]
        .into_iter()
        .find_map(|(origin, tail)| {
            let used = header_width(title, origin, tail);
            (used < width).then(|| ruled(title.to_string(), origin, width - used, tail))
        });
    fitted.unwrap_or_else(|| {
        let room = width - header_width("", None, None) - 1;
        ruled(clipped(title, room), None, 1, None)
    })
}

pub fn clip(text: &str, width: Columns) -> String {
    clipped(text, usize::from(width.0))
}

fn clipped(text: &str, width: usize) -> String {
    match text.width() <= width {
        true => text.to_string(),
        false if width == 0 => String::new(),
        false => format!("{}…", truncate_to_width(text, width - 1)),
    }
}

fn part(tone: Tone, text: impl Into<String>) -> Part {
    Part {
        text: text.into(),
        tone,
    }
}

fn header_width(title: &str, origin: Option<&str>, tail: Option<&str>) -> usize {
    let lead = LEAD.width() + title.width() + 1;
    let origin = origin.map_or(0, |origin| origin.width() + 1);
    let tail = tail.map_or(0, |tail| tail.width() + END.width() + 2);
    lead + origin + tail
}

fn ruled(title: String, origin: Option<&str>, fill: usize, tail: Option<&str>) -> Line {
    let gap = origin.map_or_else(|| " ".to_string(), |origin| format!(" {origin} "));
    let mut parts = vec![
        part(Tone::Dim, LEAD),
        part(Tone::Title, title),
        part(Tone::Plain, gap),
        part(Tone::Dim, RULE.repeat(fill)),
    ];
    if let Some(tail) = tail {
        parts.push(part(Tone::Plain, format!(" {tail} ")));
        parts.push(part(Tone::Dim, END));
    }
    Line(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthStr;

    fn header(width: u16) -> Line {
        let header = RuleHeader {
            title: "auth",
            origin: Some("← main"),
            tail: Some("calm-otter"),
        };
        rule_header(&header, Columns(width))
    }

    #[test]
    fn a_rule_header_tones_the_title_and_the_rules() {
        let expected = Line(vec![
            part(Tone::Dim, "―― "),
            part(Tone::Title, "auth"),
            part(Tone::Plain, " ← main "),
            part(Tone::Dim, "―"),
            part(Tone::Plain, " calm-otter "),
            part(Tone::Dim, "――"),
        ]);
        assert_eq!(header(30), expected);
        assert_eq!(header(30).plain(), "―― auth ← main ― calm-otter ――");
    }

    #[test]
    fn a_rule_header_drops_the_tail_then_the_origin_then_clips_the_title() {
        assert_eq!(
            header(29).plain(),
            format!("―― auth ← main {}", "―".repeat(14))
        );
        assert_eq!(header(15).plain(), format!("―― auth {}", "―".repeat(7)));
        assert_eq!(header(8).plain(), "―― au… ―");
        assert_eq!(header(7), Line(vec![part(Tone::Title, "auth")]));
        assert_eq!(header(3).plain(), "au…");
        for width in 0..=60u16 {
            assert!(header(width).plain().width() <= usize::from(width));
        }
    }

    #[test]
    fn a_rule_header_with_no_origin_or_tail_fills_the_width() {
        let bare = RuleHeader {
            title: "serve",
            origin: None,
            tail: None,
        };
        let shown = rule_header(&bare, Columns(20)).plain();
        assert_eq!(shown, format!("―― serve {}", "―".repeat(11)));
    }

    #[test]
    fn clip_keeps_what_fits_and_ends_a_cut_text_with_an_ellipsis() {
        assert_eq!(clip("auth", Columns(4)), "auth");
        assert_eq!(clip("auth", Columns(3)), "au…");
        assert_eq!(clip("auth", Columns(1)), "…");
        assert_eq!(clip("auth", Columns(0)), "");
        assert_eq!(clip("漢字漢", Columns(4)), "漢…");
    }

    #[test]
    fn a_pill_without_colour_is_its_word() {
        use crate::status_mode::Mode;

        let cases = [
            (Pill::Mode(Mode::Hold), "HOLD"),
            (Pill::Mode(Mode::Nap), "NAP"),
            (Pill::Mode(Mode::Inbox), "INBOX"),
            (Pill::Mode(Mode::Work), "WORK"),
            (Pill::Mode(Mode::Idle), "IDLE"),
            (Pill::Ask, "ASK"),
        ];
        for (pill, word) in cases {
            assert_eq!(pill.label(), word);
            let line = Line(vec![part(Tone::Pill(pill), pill.label())]);
            assert_eq!(line.plain(), word);
        }
        let tones = Line(vec![
            part(Tone::Done, "✓"),
            part(Tone::Attention, "?"),
            part(Tone::Blocked, "✗"),
            part(Tone::Active, "●"),
        ]);
        assert_eq!(tones.plain(), "✓?✗●");
    }
}
