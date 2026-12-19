use std::collections::HashMap;
use std::num::NonZeroU16;

const ROWS: u16 = 40;
const COLS: u16 = 160;
const SCROLLBACK: usize = 10_000;

fn parser() -> Option<vt100::Parser> {
    Some(vt100::Parser::new(
        NonZeroU16::new(ROWS)?,
        NonZeroU16::new(COLS)?,
        SCROLLBACK,
    ))
}

fn pieces(bytes: &[u8]) -> Vec<&[u8]> {
    let mut cuts: Vec<usize> = bytes
        .iter()
        .enumerate()
        .filter(|(at, byte)| *at > 0 && matches!(byte, b'\r' | 0x1b))
        .map(|(at, _)| at)
        .collect();
    cuts.insert(0, 0);
    cuts.push(bytes.len());
    cuts.windows(2)
        .map(|pair| &bytes[pair[0]..pair[1]])
        .collect()
}

fn lines(screen: &vt100::Screen) -> Vec<(String, bool)> {
    let (cursor_row, cursor_col) = screen.cursor_position();
    let at_bottom = screen.scrollback() == 0;
    screen
        .rows(0, COLS)
        .enumerate()
        .map(|(at, mut row)| {
            if at_bottom && at == usize::from(cursor_row) {
                let pad = usize::from(cursor_col).saturating_sub(row.chars().count());
                row.extend(std::iter::repeat_n(' ', pad));
            }
            let wraps = screen.row_wrapped(at as u16);
            (row, wraps)
        })
        .collect()
}

fn join(lines: impl IntoIterator<Item = (String, bool)>) -> String {
    let mut text = String::new();
    for (row, wraps) in lines {
        text.push_str(&row);
        if !wraps {
            text.push('\n');
        }
    }
    text
}

fn note_erased(screen: &vt100::Screen, seen: &mut HashMap<usize, String>, erased: &mut String) {
    let first = screen.scrollback_len();
    for (at, (row, _)) in lines(screen).into_iter().enumerate() {
        let Some(old) = seen.insert(first + at, row.clone()) else {
            continue;
        };
        if !old.trim().is_empty() && !row.starts_with(old.trim_end()) {
            erased.push_str(&old);
            erased.push('\n');
        }
    }
}

fn whole(screen: &mut vt100::Screen) -> String {
    let mut offset = screen.scrollback_len();
    let mut text = String::new();
    loop {
        screen.set_scrollback(offset);
        let shown = if offset == 0 {
            usize::from(ROWS)
        } else {
            usize::from(ROWS).min(offset)
        };
        text.push_str(&join(lines(screen).into_iter().take(shown)));
        if offset == 0 {
            return text;
        }
        offset = offset.saturating_sub(usize::from(ROWS));
    }
}

pub(super) fn screen_text(bytes: &[u8]) -> String {
    let Some(mut parser) = parser() else {
        return String::new();
    };
    let mut seen = HashMap::new();
    let mut text = String::new();
    for piece in pieces(bytes) {
        note_erased(parser.screen(), &mut seen, &mut text);
        parser.process(piece);
    }
    note_erased(parser.screen(), &mut seen, &mut text);
    text.push_str(&whole(parser.screen_mut()));
    text.trim_end_matches('\n').to_string()
}

pub(super) fn visible_text(bytes: &[u8]) -> String {
    let Some(mut parser) = parser() else {
        return String::new();
    };
    parser.process(bytes);
    join(lines(parser.screen()))
        .trim_end_matches('\n')
        .to_string()
}

#[test]
fn a_redrawn_status_line_reads_as_one_line_on_the_screen() {
    let screen = visible_text(b"pair old-zq\r\x1b[2Kpair new-zq");
    assert_eq!(screen, "pair new-zq");
}

#[test]
fn a_line_cleared_in_the_same_chunk_stays_in_the_history_and_leaves_the_screen() {
    let bytes = b"gone-zq\r\x1b[2Kstays-zq";
    assert!(screen_text(bytes).contains("gone-zq"));
    assert!(!visible_text(bytes).contains("gone-zq"));
}

#[test]
fn the_cursor_row_keeps_the_blanks_before_the_cursor() {
    assert_eq!(visible_text(b"use option "), "use option ");
    assert!(screen_text(b"use option ").contains("use option "));
}

#[test]
fn the_screen_keeps_lines_that_scrolled_off_the_top() {
    let bytes: Vec<u8> = (0..100)
        .flat_map(|n| format!("line-{n}-zq\r\n").into_bytes())
        .collect();
    let screen = screen_text(&bytes);
    assert_eq!(screen.lines().count(), 100);
    assert!(screen.starts_with("line-0-zq\nline-1-zq"), "{screen}");
    assert!(screen.ends_with("line-99-zq"), "{screen}");
}
