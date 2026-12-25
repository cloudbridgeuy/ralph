use crate::render::{escape, Tone};
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillShape {
    Square,
    Round,
}

impl PillShape {
    fn as_str(self) -> &'static str {
        match self {
            PillShape::Square => "square",
            PillShape::Round => "round",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillVariant {
    Tint,
    Outline,
}

impl PillVariant {
    fn attribute(self) -> &'static str {
        match self {
            PillVariant::Tint => "",
            PillVariant::Outline => " variant=\"outline\"",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Check,
    Cross,
    Warning,
    Info,
    Dot,
    Pause,
}

impl Icon {
    fn path(self) -> &'static str {
        match self {
            Icon::Check => "M3 8L6.5 11.5L13 4.5",
            Icon::Cross => "M4 4L12 12M12 4L4 12",
            Icon::Warning => "M8 2L15 14H1ZM8 6V9M8 11.5V12",
            Icon::Info => "M8 7V12M8 4V4.5",
            Icon::Dot => "M8 5.5A2.5 2.5 0 1 1 8 10.5A2.5 2.5 0 1 1 8 5.5Z",
            Icon::Pause => "M6 4V12M10 4V12",
        }
    }
}

fn icon_svg(icon: Icon) -> String {
    format!(
        "<svg class=\"icon\" aria-hidden=\"true\" focusable=\"false\" viewBox=\"0 0 16 16\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"{}\"/></svg>",
        icon.path()
    )
}

/// The CSS cuts the pill's text (`r-pill > span`) at 32ch, so only longer text needs its full form
/// in a tooltip. The title check uses display width as an approximation of ch.
const CUT_AT_WIDTH: usize = 32;

fn title_attribute(text: &str) -> String {
    if text.width() > CUT_AT_WIDTH {
        format!(" title=\"{}\"", escape(text))
    } else {
        String::new()
    }
}

pub fn pill(tone: Tone, shape: PillShape, icon: Option<Icon>, text: &str) -> String {
    pill_with(PillVariant::Tint, tone, shape, icon, text)
}

pub fn pill_with(
    variant: PillVariant,
    tone: Tone,
    shape: PillShape,
    icon: Option<Icon>,
    text: &str,
) -> String {
    format!(
        "<r-pill tone=\"{}\" shape=\"{}\"{}{}>{}<span>{}</span></r-pill>",
        tone.as_str(),
        shape.as_str(),
        variant.attribute(),
        title_attribute(text),
        icon.map(icon_svg).unwrap_or_default(),
        escape(text)
    )
}

#[cfg(test)]
mod tests {
    use super::{pill, pill_with, Icon, PillShape, PillVariant};
    use crate::render::golden::{assert_golden, hostile_text};
    use crate::render::Tone;

    #[test]
    fn long_hostile_text_is_escaped_in_title() {
        let text = hostile_text().repeat(2);
        assert_golden(
            "pill_long_hostile",
            &pill(Tone::Warn, PillShape::Round, None, &text),
        );
    }

    #[test]
    fn title_starts_past_32_columns() {
        for (name, text, titled) in [
            ("short", "idle".to_string(), false),
            ("32 two-byte letters", "é".repeat(32), false),
            ("33 two-byte letters", "é".repeat(33), true),
            ("16 wide letters", "漢".repeat(16), false),
            ("17 wide letters", "漢".repeat(17), true),
        ] {
            let html = pill(Tone::Ok, PillShape::Round, None, &text);
            assert_eq!(html.contains("title="), titled, "{name}");
        }
    }

    #[test]
    fn outline_pill() {
        assert_golden(
            "pill_outline",
            &pill_with(
                PillVariant::Outline,
                Tone::Info,
                PillShape::Round,
                Some(Icon::Info),
                "queued",
            ),
        );
    }

    #[test]
    fn hostile_text_is_escaped() {
        assert_golden(
            "pill_hostile",
            &pill(Tone::Warn, PillShape::Round, None, hostile_text()),
        );
    }
}
