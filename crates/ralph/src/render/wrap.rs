use std::ops::Range;
use std::sync::OnceLock;

use termimad::minimad::Compound;
use termimad::{CompositeKind, FmtComposite, FmtLine, FmtText, MadSkin};
use unicode_linebreak::linebreaks;
use unicode_width::UnicodeWidthChar;

use super::marker::{is_closing_marker, is_marker};
use super::table_records::fit_table;

static WRAP_CAP: OnceLock<usize> = OnceLock::new();

pub fn cap_wrap_width(cap: Option<usize>) {
    if let Some(cap) = cap {
        WRAP_CAP.get_or_init(|| cap);
    }
}

pub fn wrap_width(terminal: usize) -> usize {
    capped_width(terminal, WRAP_CAP.get().copied())
}

fn capped_width(terminal: usize, cap: Option<usize>) -> usize {
    cap.map_or(terminal, |cap| cap.min(terminal))
}

enum Piece<'s> {
    Text(FmtComposite<'s>),
    Table(Vec<FmtLine<'s>>),
}

fn pieces(lines: Vec<FmtLine<'_>>) -> Vec<Piece<'_>> {
    let mut pieces = Vec::new();
    for line in lines {
        match line {
            FmtLine::Normal(composite) => pieces.push(Piece::Text(composite)),
            other => match pieces.last_mut() {
                Some(Piece::Table(run)) => run.push(other),
                _ => pieces.push(Piece::Table(vec![other])),
            },
        }
    }
    pieces
}

pub fn render_prose(skin: &MadSkin, src: &str, width: usize) -> String {
    render_linked_prose(skin, src, width, &[])
}

pub(super) fn render_linked_prose(
    skin: &MadSkin,
    src: &str,
    width: usize,
    spans: &[super::hyperlink::Span],
) -> String {
    let mut lines: Vec<_> = pieces(skin.text(src, None).lines)
        .into_iter()
        .flat_map(|piece| match piece {
            Piece::Text(composite) => wrap_composite(composite, width, skin)
                .into_iter()
                .map(FmtLine::Normal)
                .collect(),
            Piece::Table(run) => fit_table(run, width, skin),
        })
        .collect();
    for line in &mut lines {
        if spans.is_empty() {
            break;
        }
        match line {
            FmtLine::Normal(composite) => super::hyperlink::decorate(composite, src, spans),
            FmtLine::TableRow(row) => {
                for cell in &mut row.cells {
                    super::hyperlink::decorate(cell, src, spans);
                }
            }
            _ => {}
        }
    }
    FmtText {
        skin,
        lines,
        width: Some(width),
    }
    .to_string()
}

pub(super) fn wrap_composite<'s>(
    composite: FmtComposite<'s>,
    width: usize,
    skin: &MadSkin,
) -> Vec<FmtComposite<'s>> {
    let (left, right) = skin.line_style(composite.kind).margins_in(Some(width));
    let available = width.saturating_sub(left + right);
    if composite.kind == CompositeKind::Code || composite.visible_length <= available {
        return vec![composite];
    }
    let follow_up = follow_up_kind(composite.kind);
    let first = available.saturating_sub(skin.visible_composite_length(composite.kind, &[]));
    let rest = available.saturating_sub(skin.visible_composite_length(follow_up, &[]));
    let text: String = composite.compounds.iter().map(|c| c.src).collect();
    break_lines(&text, first, rest)
        .iter()
        .enumerate()
        .map(|(index, range)| {
            let mut line = FmtComposite {
                kind: if index == 0 {
                    composite.kind
                } else {
                    follow_up
                },
                compounds: slice_compounds(&composite.compounds, range),
                visible_length: 0,
                spacing: composite.spacing,
            };
            line.recompute_width(skin);
            line
        })
        .collect()
}

fn follow_up_kind(kind: CompositeKind) -> CompositeKind {
    match kind {
        CompositeKind::ListItem(depth) => CompositeKind::ListItemFollowUp(depth),
        CompositeKind::OrderedListItem { level, index } => {
            CompositeKind::OrderedListItemFollowUp { level, index }
        }
        other => other,
    }
}

pub(super) fn slice_compounds<'s>(
    compounds: &[Compound<'s>],
    range: &Range<usize>,
) -> Vec<Compound<'s>> {
    let mut offset = 0;
    compounds
        .iter()
        .filter_map(|compound| {
            let (low, high) = (offset, offset + compound.src.len());
            offset = high;
            let (start, end) = (range.start.max(low), range.end.min(high));
            (start < end).then(|| compound.sub(start - low, end - low))
        })
        .collect()
}

pub fn break_lines(text: &str, first: usize, rest: usize) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut fit = None;
    let breaks = break_opportunities(text);
    let mut next = 0;
    while let Some(&end) = breaks.get(next) {
        let limit = if lines.is_empty() { first } else { rest }.max(1);
        let segment = &text[start..end];
        let fitted = if end == text.len() {
            segment.trim_end()
        } else {
            trim_breaking_end(segment)
        };
        if end <= start || columns(fitted) <= limit {
            fit = (end > start).then_some(end);
            next += 1;
            continue;
        }
        let cut = fit.take().unwrap_or_else(|| hard_cut(text, start, limit));
        lines.push(start..start + trim_breaking_end(&text[start..cut]).len());
        start = cut;
    }
    if start < text.len() || lines.is_empty() {
        lines.push(start..text.trim_end().len().max(start));
    }
    lines
}

fn break_opportunities(text: &str) -> Vec<usize> {
    let mut visible = String::with_capacity(text.len());
    let mut origin = Vec::with_capacity(text.len());
    let mut previous_end = 0;
    for (index, ch) in text.char_indices().filter(|&(_, ch)| !is_marker(ch)) {
        origin.extend(std::iter::repeat_n(previous_end, ch.len_utf8()));
        visible.push(ch);
        previous_end = index + ch.len_utf8();
    }
    linebreaks(&visible)
        .map(|(index, _)| origin.get(index).copied().unwrap_or(text.len()))
        .collect()
}

fn hard_cut(text: &str, start: usize, limit: usize) -> usize {
    let mut used = 0;
    let mut taken_end = None;
    for (index, ch) in text[start..].char_indices() {
        if is_marker(ch) {
            if is_closing_marker(ch) && taken_end == Some(index) {
                taken_end = Some(index + ch.len_utf8());
            }
            continue;
        }
        used += ch.width().unwrap_or(0);
        if used > limit {
            return start + taken_end.unwrap_or_else(|| closing_run_end(text, start, index, ch));
        }
        taken_end = Some(index + ch.len_utf8());
    }
    text.len()
}

fn closing_run_end(text: &str, start: usize, index: usize, ch: char) -> usize {
    let after = index + ch.len_utf8();
    let closing: usize = text[start + after..]
        .chars()
        .take_while(|&next| is_closing_marker(next))
        .map(char::len_utf8)
        .sum();
    after + closing
}

fn trim_breaking_end(text: &str) -> &str {
    text.trim_end_matches(|ch: char| ch.is_whitespace() && ch != '\u{A0}')
}

pub(super) fn columns(text: &str) -> usize {
    text.chars().map(marker_free_width).sum()
}

fn marker_free_width(ch: char) -> usize {
    if is_marker(ch) {
        0
    } else {
        ch.width().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::{markdown_skin, Palette};

    #[test]
    fn wrap_cap_narrows_but_never_widens_the_terminal() {
        assert_eq!(capped_width(200, None), 200);
        assert_eq!(capped_width(200, Some(80)), 80);
        assert_eq!(capped_width(60, Some(80)), 60);
    }

    #[test]
    fn markers_take_no_columns_when_breaking() {
        let text = "\u{FDD1}abcd\u{FDD0} ef";
        assert_eq!(columns(text), 7);
        assert_eq!(wrap(text, 7), vec![text]);
        assert_eq!(
            hard_cut("\u{FDD1}ab\u{FDD0}cd", 0, 3),
            "\u{FDD1}ab\u{FDD0}c".len()
        );
    }

    #[test]
    fn noncharacter_markers_report_zero_width_only_through_the_marker_check() {
        for code in 0xFDD0..=0xFDDA {
            let ch = char::from_u32(code).unwrap();
            assert!(is_marker(ch));
            assert_eq!(marker_free_width(ch), 0);
        }
        assert_eq!(marker_free_width('\u{E000}'), 1);
    }

    fn wrap(text: &str, width: usize) -> Vec<&str> {
        break_lines(text, width, width)
            .into_iter()
            .map(|range| &text[range])
            .collect()
    }

    fn strip_ansi(text: &str) -> String {
        let mut out = String::new();
        let mut chars = text.chars();
        while let Some(ch) = chars.next() {
            if ch == '\x1b' {
                chars.by_ref().find(|ch| ch.is_ascii_alphabetic());
            } else {
                out.push(ch);
            }
        }
        out
    }

    #[test]
    fn breaks_at_spaces_and_drops_trailing_space() {
        assert_eq!(
            wrap("the quick brown fox jumps", 10),
            ["the quick", "brown fox", "jumps"]
        );
    }

    #[test]
    fn short_text_stays_on_one_line() {
        assert_eq!(wrap("fits", 10), ["fits"]);
        assert_eq!(wrap("", 10), [""]);
    }

    #[test]
    fn first_line_can_be_narrower() {
        let text = "aaa bbb ccc";
        let lines: Vec<&str> = break_lines(text, 3, 7)
            .into_iter()
            .map(|range| &text[range])
            .collect();
        assert_eq!(lines, ["aaa", "bbb ccc"]);
    }

    #[test]
    fn cjk_counts_two_columns_and_breaks_between_ideographs() {
        assert_eq!(wrap("日本語のテキスト", 6), ["日本語", "のテキ", "スト"]);
    }

    #[test]
    fn emoji_counts_two_columns() {
        assert_eq!(wrap("📬 inbox 📬 mail", 8), ["📬 inbox", "📬 mail"]);
    }

    #[test]
    fn long_url_breaks_after_slash_not_mid_word() {
        assert_eq!(
            wrap("see https://example.com/some/long/path now", 20),
            ["see https://", "example.com/some/", "long/path now"]
        );
    }

    #[test]
    fn word_longer_than_width_is_cut_by_columns() {
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
    }

    #[test]
    fn wide_char_wider_than_width_still_progresses() {
        assert_eq!(wrap("日本", 1), ["日", "本"]);
    }

    #[test]
    fn no_break_before_closing_punctuation() {
        assert_eq!(wrap("aaa bbb!", 6), ["aaa", "bbb!"]);
    }

    #[test]
    fn markers_are_zero_width_and_move_with_the_next_word() {
        let text = "see \u{200B}docs\u{200C} \u{2061}#303\u{2062} now";
        assert_eq!(
            wrap(text, 4),
            ["see", "\u{200B}docs\u{200C}", "\u{2061}#303\u{2062}", "now"]
        );
    }

    #[test]
    fn round_pill_caps_count_one_column_and_never_split() {
        let pill = "\u{FDD1}\u{E0B6}\u{FDDB}\u{A0}Done\u{A0}3\u{A0}\u{FDD0}\u{E0B4}\u{FDD6}";
        let text = format!("aa {pill} bb");
        assert_eq!(columns(&text), 3 + 1 + 8 + 1 + 3);
        for width in 10..=20 {
            let lines = wrap(&text, width);
            assert_eq!(
                lines.iter().filter(|line| line.contains(pill)).count(),
                1,
                "{width}: {lines:?}"
            );
        }
    }

    const ROUND_PILL: &str = "\u{FDD1}\u{E0B6}\u{FDDB}\u{A0}Done\u{A0}\u{FDD0}\u{E0B4}\u{FDD6}";

    #[test]
    fn an_exact_fit_hard_cut_never_ends_a_line_on_an_opening_marker() {
        let text = format!("foo({ROUND_PILL})");
        let ranges = break_lines(&text, 4, 4);
        for range in &ranges {
            assert!(
                !text[range.clone()]
                    .chars()
                    .next_back()
                    .is_some_and(|ch| is_marker(ch) && !is_closing_marker(ch)),
                "{:?}",
                ranges.iter().map(|r| &text[r.clone()]).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn an_exact_fit_hard_cut_keeps_the_tone_marker_with_the_left_cap() {
        let text = format!("foo({ROUND_PILL})");
        let lines = wrap(&text, 4);
        let cap_line = lines.iter().find(|line| line.contains('\u{E0B6}')).unwrap();
        assert!(cap_line.starts_with('\u{FDD1}'), "{lines:?}");
    }

    #[test]
    fn closing_markers_stay_with_the_text_before_them_and_opening_markers_move() {
        let text = format!("foo({ROUND_PILL})");
        let lines = wrap(&text, 4 + 1 + 1 + 4 + 1);
        assert_eq!(
            lines,
            [
                "foo(\u{FDD1}\u{E0B6}\u{FDDB}\u{A0}Done\u{A0}\u{FDD0}",
                "\u{E0B4}\u{FDD6})"
            ]
        );
    }

    #[test]
    fn a_closing_run_before_an_opening_marker_splits_between_them() {
        assert_eq!(
            hard_cut("a\u{FDD0}\u{FDD6}\u{FDD1}bc", 0, 1),
            "a\u{FDD0}\u{FDD6}".len()
        );
    }

    #[test]
    fn closing_markers_stay_with_an_over_wide_first_char() {
        let text = "日\u{FDD0}x";
        assert_eq!(hard_cut(text, 0, 1), "日\u{FDD0}".len());
        let text = "日\u{FDD0}";
        let lines: Vec<&str> = break_lines(text, 1, 1)
            .into_iter()
            .map(|range| &text[range])
            .collect();
        assert!(
            lines
                .iter()
                .all(|line| line.chars().any(|ch| !is_marker(ch))),
            "{lines:?}"
        );
    }

    #[test]
    fn a_hard_cut_right_after_an_inner_nbsp_keeps_the_nbsp() {
        let text = "ab\u{A0}cd";
        let lines: Vec<&str> = break_lines(text, 3, 3)
            .into_iter()
            .map(|range| &text[range])
            .collect();
        assert_eq!(lines, ["ab\u{A0}", "cd"]);
    }

    #[test]
    fn a_trailing_nbsp_at_the_end_of_the_text_is_ignored_for_width() {
        let text = "abc\u{A0}";
        let lines: Vec<&str> = break_lines(text, 3, 3)
            .into_iter()
            .map(|range| &text[range])
            .collect();
        assert_eq!(lines, ["abc"]);
    }

    #[test]
    fn an_nbsp_before_a_break_space_survives_the_fit_check() {
        let text = "ab\u{A0} cd";
        let lines: Vec<&str> = break_lines(text, 3, 3)
            .into_iter()
            .map(|range| &text[range])
            .collect();
        assert_eq!(lines, ["ab\u{A0}", "cd"]);
    }

    #[test]
    fn an_nbsp_followed_by_several_spaces_keeps_the_nbsp() {
        let text = "ab\u{A0}  cd";
        let lines: Vec<&str> = break_lines(text, 3, 3)
            .into_iter()
            .map(|range| &text[range])
            .collect();
        assert_eq!(lines, ["ab\u{A0}", "cd"]);
    }

    #[test]
    fn trim_breaking_end_trims_whitespace_but_not_nbsp() {
        assert_eq!(trim_breaking_end("ab \t\n"), "ab");
        assert_eq!(trim_breaking_end("ab\u{A0}"), "ab\u{A0}");
        assert_eq!(trim_breaking_end("ab\u{A0} "), "ab\u{A0}");
        assert_eq!(trim_breaking_end(" \u{A0} "), " \u{A0}");
        assert_eq!(trim_breaking_end(""), "");
    }

    #[test]
    fn markers_before_a_too_wide_char_leave_no_marker_only_line() {
        let text = "\u{FDD1}日本";
        let lines = wrap(text, 1);
        assert!(
            lines
                .iter()
                .all(|line| line.chars().any(|ch| !is_marker(ch))),
            "{lines:?}"
        );
    }

    #[test]
    fn markers_add_no_break_opportunity() {
        assert_eq!(
            wrap("(\u{200B}abc\u{200C})", 3),
            ["(\u{200B}ab", "c\u{200C})"]
        );
    }

    #[test]
    fn prose_wraps_list_items_with_follow_up_lines() {
        let skin = markdown_skin(&Palette::default());
        let rendered = strip_ansi(&render_prose(&skin, "* alpha beta gamma delta", 14));
        let lines: Vec<&str> = rendered.lines().map(str::trim_end).collect();
        assert_eq!(lines, ["• alpha beta", "  gamma delta"]);
    }

    #[test]
    fn prose_keeps_bold_style_on_both_sides_of_a_break() {
        let skin = markdown_skin(&Palette::default());
        let rendered = render_prose(&skin, "**aaaa bbbb**", 6);
        let lines: Vec<&str> = rendered.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|line| line.contains("\x1b[1m")));
    }

    #[test]
    fn prose_keeps_tables_fitted_to_width() {
        let skin = markdown_skin(&Palette::default());
        let src = "|a|b|\n|-|-|\n|one two three four|five six seven eight|\n";
        let rendered = strip_ansi(&render_prose(&skin, src, 40));
        assert!(
            rendered.lines().all(|line| columns(line) <= 40),
            "{rendered}"
        );
        assert!(rendered.contains('│'));
    }

    #[test]
    fn prose_keeps_every_row_when_fitting_wraps_cells() {
        let skin = markdown_skin(&Palette::default());
        let src = "|a|b|\n|-|-|\n|one two three four|five six seven eight|\n|last|row|\n";
        let rendered = strip_ansi(&render_prose(&skin, src, 24));
        assert!(rendered.contains("last"), "{rendered}");
        assert!(rendered.contains("eight"), "{rendered}");
    }

    #[test]
    fn prose_wraps_inside_both_margins() {
        let mut skin = markdown_skin(&Palette::default());
        skin.paragraph.left_margin = 1;
        skin.paragraph.right_margin = 3;
        let rendered = strip_ansi(&render_prose(&skin, "aaaa bbbb cccc", 12));
        let lines: Vec<&str> = rendered.lines().map(str::trim).collect();
        assert_eq!(lines, ["aaaa", "bbbb", "cccc"]);
    }

    #[test]
    fn prose_never_wraps_code_lines() {
        let skin = markdown_skin(&Palette::default());
        let rendered = strip_ansi(&render_prose(&skin, "```\naaaa bbbb cccc\n```", 8));
        let lines: Vec<&str> = rendered.lines().map(str::trim).collect();
        assert_eq!(lines, ["aaaa bbbb cccc"]);
    }

    #[test]
    fn prose_slices_compounds_after_a_styled_one() {
        let skin = markdown_skin(&Palette::default());
        let rendered = strip_ansi(&render_prose(&skin, "aa **bb** cc dd", 6));
        let lines: Vec<&str> = rendered.lines().map(str::trim_end).collect();
        assert_eq!(lines, ["aa bb", "cc dd"]);
    }

    #[test]
    fn prose_hard_cut_at_a_style_boundary_adds_no_empty_styled_compound() {
        let skin = markdown_skin(&Palette::default());
        let rendered = render_prose(&skin, "aaaa**bb**", 4);
        let lines: Vec<&str> = rendered.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(!lines[0].contains("\x1b[1m"), "{rendered:?}");
        assert!(lines[1].contains("\x1b[1m"), "{rendered:?}");
    }
}
