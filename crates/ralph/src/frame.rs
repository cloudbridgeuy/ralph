use crate::ansi::{fg, BOLD, DIM, RESET};
use crate::markdown::Palette;
use ralph_core::worker::{ReportKind, ReportStatus};
use termimad::crossterm::style::Color;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const FRAME_WIDTH: usize = 4;
const ELLIPSIS: char = '…';
const STATUS_DOT: &str = "●";

pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            out.push(ch);
            continue;
        }
        match chars.peek() {
            Some('[') => {
                chars.next();
                let _ = chars.by_ref().find(|ch| ('\x40'..='\x7e').contains(ch));
            }
            Some(']') => {
                chars.next();
                while let Some(ch) = chars.next() {
                    if ch == '\x07' {
                        break;
                    }
                    if ch == '\x1b' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

pub fn display_width(text: &str) -> usize {
    strip_ansi(text).width()
}

pub fn frame(rows: &[String], border: &str) -> String {
    let inner = rows.iter().map(|row| display_width(row)).max().unwrap_or(0);
    let rule = "─".repeat(inner + 2);
    let body = rows.iter().map(|row| {
        let pad = " ".repeat(inner - display_width(row));
        format!("{border}│{RESET} {row}{pad} {border}│{RESET}")
    });
    std::iter::once(format!("{border}╭{rule}╮{RESET}"))
        .chain(body)
        .chain(std::iter::once(format!("{border}╰{rule}╯{RESET}")))
        .collect::<Vec<_>>()
        .join("\n")
}

fn truncate_to_width(text: &str, max: usize) -> String {
    if text.width() <= max {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let width = ch.width().unwrap_or(0);
        if used + width + 1 > max {
            break;
        }
        out.push(ch);
        used += width;
    }
    if max > 0 {
        out.push(ELLIPSIS);
    }
    out
}

fn status_color(status: ReportKind, palette: &Palette) -> Option<Color> {
    match status {
        ReportKind::Worker(ReportStatus::Done) => palette.done,
        ReportKind::Worker(ReportStatus::Blocked) => palette.blocked,
        ReportKind::Check => palette.waiting,
        ReportKind::Worker(ReportStatus::Question)
        | ReportKind::Warning
        | ReportKind::Watch
        | ReportKind::Merged
        | ReportKind::View
        | ReportKind::ThreadClosed
        | ReportKind::External => None,
    }
}

pub fn worker_header(
    worker: &str,
    status: ReportKind,
    terminal_width: usize,
    palette: Option<&Palette>,
) -> String {
    let Some(palette) = palette else {
        return format!("[worker {worker} · {status}]");
    };
    let fixed = format!("{STATUS_DOT} worker  · {status}").width();
    let room = terminal_width.saturating_sub(FRAME_WIDTH + fixed);
    let worker = truncate_to_width(worker, room);
    let tint = fg(status_color(status, palette));
    let row = format!(
        "{tint}{STATUS_DOT}{RESET} {DIM}worker{RESET} {BOLD}{worker}{RESET} {DIM}·{RESET} {BOLD}{tint}{status}{RESET}"
    );
    frame(&[row], &fg(palette.border))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ansi::{BLUE, GREEN, RED};

    const DONE: ReportKind = ReportKind::Worker(ReportStatus::Done);
    const BLOCKED: ReportKind = ReportKind::Worker(ReportStatus::Blocked);

    fn colored(worker: &str, status: ReportKind, width: usize) -> String {
        worker_header(worker, status, width, Some(&Palette::default()))
    }

    #[test]
    fn osc_contributes_zero_columns() {
        for text in [
            "a\x1b]8;;https://a/日本\x1b\\b\x1b]8;;\x1b\\c",
            "a\x1b]8;;https://a\x07b\x1b]8;;\x07c",
            "\x1b[31ma\x1b]0;title\x07b\x1b[0mc",
        ] {
            assert_eq!(strip_ansi(text), "abc");
            assert_eq!(display_width(text), 3);
        }
    }

    #[test]
    fn strip_ansi_drops_unknown_and_truncated_escapes() {
        for (text, expected) in [
            ("a\x1bqb", "aqb"),
            ("a\x1b", "a"),
            ("a\x1b[31", "a"),
            ("a\x1b]8;;https://a", "a"),
            ("a\x1b\\b", "a\\b"),
            ("a\x07b", "a\x07b"),
            ("a\x1b]0;title\x1b\\b", "ab"),
            ("a\x1b]0;title\x07b", "ab"),
        ] {
            assert_eq!(strip_ansi(text), expected, "{text:?}");
            assert!(!strip_ansi(text).contains('\x1b'));
        }
    }

    #[test]
    fn plain_header_when_not_color() {
        assert_eq!(
            worker_header("GUZ-476", DONE, 80, None),
            "[worker GUZ-476 · done]"
        );
    }

    #[test]
    fn colored_header_is_boxed() {
        assert_eq!(
            strip_ansi(&colored("GUZ-476", DONE, 80)),
            "╭─────────────────────────╮\n│ ● worker GUZ-476 · done │\n╰─────────────────────────╯"
        );
    }

    #[test]
    fn status_colors_follow_meaning() {
        let palette = Palette::default();
        for kind in ReportKind::ALL {
            let expected = match kind {
                ReportKind::Worker(ReportStatus::Done) => Some(Color::DarkGreen),
                ReportKind::Worker(ReportStatus::Blocked) => Some(Color::DarkRed),
                ReportKind::Check => Some(Color::DarkYellow),
                ReportKind::Worker(ReportStatus::Question)
                | ReportKind::Warning
                | ReportKind::Watch
                | ReportKind::Merged
                | ReportKind::View
                | ReportKind::ThreadClosed
                | ReportKind::External => None,
            };
            assert_eq!(status_color(kind, &palette), expected, "{kind}");
        }
        assert!(colored("a", BLOCKED, 80).contains(RED));
        assert!(colored("a", DONE, 80).starts_with(BLUE));
    }

    #[test]
    fn header_uses_palette_border_and_status() {
        let palette = Palette {
            border: Some(Color::Magenta),
            done: Some(Color::Cyan),
            ..Palette::default()
        };
        let out = worker_header("a", DONE, 80, Some(&palette));
        assert!(out.starts_with("\x1b[95m"));
        assert!(out.contains("\x1b[96m"));
        assert!(!out.contains(GREEN));
    }

    #[test]
    fn wide_worker_ids_align_by_display_width() {
        let out = strip_ansi(&colored("作業", DONE, 80));
        let widths: Vec<usize> = out.lines().map(UnicodeWidthStr::width).collect();
        assert!(widths.iter().all(|w| *w == widths[0]));
    }

    #[test]
    fn long_worker_ids_are_cut_to_fit_terminal() {
        let out = strip_ansi(&colored(&"x".repeat(100), DONE, 30));
        assert!(out.lines().all(|line| line.width() <= 30));
        assert!(out.contains('…'));
    }

    #[test]
    fn truncate_to_width_keeps_room_for_the_ellipsis() {
        assert_eq!(truncate_to_width("abc", 3), "abc");
        assert_eq!(truncate_to_width("abcdef", 4), "abc…");
        assert_eq!(truncate_to_width("作業x", 3), "作…");
    }

    #[test]
    fn truncate_to_width_zero_is_empty() {
        assert_eq!(truncate_to_width("abc", 0), "");
    }

    #[test]
    fn frame_pads_rows_to_widest() {
        assert_eq!(
            strip_ansi(&frame(&["ab".to_string(), "a".to_string()], "")),
            "╭────╮\n│ ab │\n│ a  │\n╰────╯"
        );
    }
}
