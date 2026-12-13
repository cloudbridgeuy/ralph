use unicode_linebreak::linebreaks;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::{ThinkingMode, Thought};

#[derive(Default)]
struct Row {
    text: String,
    painted: usize,
    spaces: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Boundary {
    More,
    Line,
    Pause,
    End,
}

enum Layout {
    Stay(usize),
    Wrap { paint_to: usize, resume_at: usize },
    Skip(usize),
}

fn breaking_space(ch: char) -> bool {
    ch.is_whitespace() && ch != '\u{a0}'
}

impl Row {
    fn layout(&self, width: usize, boundary: Boundary) -> Layout {
        let occupied = self
            .text
            .grapheme_indices(true)
            .map(|(start, text)| start + text.len())
            .find(|end| *end >= self.painted)
            .unwrap_or(0);
        if self.painted > 0 && UnicodeWidthStr::width(&self.text[..occupied]) > width {
            return Layout::Wrap {
                paint_to: occupied,
                resume_at: occupied,
            };
        }
        let mut breaks = linebreaks(&self.text).peekable();
        let (mut cells, mut trimmed, mut trimmed_cells, mut fit) = (0, 0, 0, 0);
        let mut fitting_break = None;
        for (start, grapheme) in self.text.grapheme_indices(true) {
            let end = start + grapheme.len();
            cells += UnicodeWidthStr::width(grapheme);
            if !grapheme.chars().all(breaking_space) {
                (trimmed, trimmed_cells) = (end, cells);
            }
            if cells <= width {
                fit = end;
            }
            while breaks.peek().is_some_and(|(offset, _)| *offset < end) {
                breaks.next();
            }
            if end < self.text.len()
                && breaks.next_if(|(offset, _)| *offset == end).is_some()
                && trimmed >= self.painted
                && trimmed_cells <= width
            {
                fitting_break = Some((trimmed, end));
            }
        }
        if cells <= width {
            return Layout::Stay(if boundary == Boundary::More {
                fitting_break.map_or(self.text.len(), |(end, _)| end)
            } else {
                self.text.len()
            });
        }
        if let Some((paint_to, resume_at)) = fitting_break {
            return Layout::Wrap {
                paint_to,
                resume_at,
            };
        }
        if fit > 0 {
            return Layout::Wrap {
                paint_to: fit,
                resume_at: fit,
            };
        }
        let next = self.text.graphemes(true).next().map_or(0, str::len);
        if next == self.text.len() && boundary == Boundary::More {
            return Layout::Stay(0);
        }
        Layout::Skip(next)
    }
}

pub struct Rail {
    mode: ThinkingMode,
    rows: u8,
    run: bool,
    row: Row,
    capped: bool,
}

impl Rail {
    pub fn new(mode: ThinkingMode) -> Self {
        Self {
            mode,
            rows: 0,
            run: false,
            row: Row::default(),
            capped: false,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.mode);
    }

    pub fn push(&mut self, input: Thought, columns: usize) -> String {
        let Thought::Chunk(text) = input else {
            return self.finish(columns, Boundary::End);
        };
        let mut out = String::new();
        if self.mode == ThinkingMode::Off || columns < 5 || self.capped {
            return out;
        }
        for grapheme in text.as_str().graphemes(true) {
            if self.capped {
                break;
            }
            self.append(grapheme, columns, &mut out);
        }
        out
    }

    fn append(&mut self, grapheme: &str, columns: usize, out: &mut String) {
        match grapheme {
            " " => {
                self.drain(columns, Boundary::More, out);
                if !self.row.text.is_empty() {
                    self.row.spaces = self.row.spaces.saturating_add(1);
                }
            }
            "\n" => {
                let had_content = !self.row.text.is_empty();
                self.drain(columns, Boundary::Line, out);
                if !had_content && self.run && self.open(out, columns) {
                    out.push('\n');
                }
                self.close(out);
                self.row = Row::default();
            }
            _ => {
                if self.row.spaces > columns - 4 {
                    self.drain(columns, Boundary::Line, out);
                    self.close(out);
                    self.row = Row::default();
                }
                self.row
                    .text
                    .extend(std::iter::repeat_n(' ', self.row.spaces));
                self.row.spaces = 0;
                self.row.text.push_str(grapheme);
                self.drain(columns, Boundary::More, out);
            }
        }
    }

    fn paint(&mut self, end: usize, columns: usize, out: &mut String) -> bool {
        if end <= self.row.painted {
            return true;
        }
        if self.row.painted == 0 && !self.open(out, columns) {
            self.row = Row::default();
            return false;
        }
        out.push_str(&self.row.text[self.row.painted..end]);
        self.row.painted = end;
        true
    }

    fn drain(&mut self, columns: usize, boundary: Boundary, out: &mut String) {
        while !self.row.text.is_empty() && !self.capped {
            let resume_at = match self.row.layout(columns - 4, boundary) {
                Layout::Stay(end) => {
                    self.paint(end, columns, out);
                    break;
                }
                Layout::Wrap {
                    paint_to,
                    resume_at,
                } => {
                    if !self.paint(paint_to, columns, out) {
                        break;
                    }
                    self.close(out);
                    resume_at
                }
                Layout::Skip(resume_at) => resume_at,
            };
            self.row.text.drain(..resume_at);
            let leading =
                self.row.text.len() - self.row.text.trim_start_matches(breaking_space).len();
            self.row.text.drain(..leading);
        }
    }

    fn open(&mut self, out: &mut String, columns: usize) -> bool {
        if self.mode == ThinkingMode::Preview && self.rows >= 6 {
            out.push_str("  │ …\n");
            self.capped = true;
            return false;
        }
        if !self.run {
            out.extend("┄ thinking".chars().take(columns));
            out.push('\n');
            self.run = true;
        }
        out.push_str("  │ ");
        self.rows = self.rows.saturating_add(1);
        true
    }

    fn close(&mut self, out: &mut String) {
        if self.row.painted > 0 {
            out.push('\n');
            self.row.painted = 0;
        }
    }

    fn finish(&mut self, columns: usize, boundary: Boundary) -> String {
        let mut out = String::new();
        if columns >= 5 {
            self.drain(columns, boundary, &mut out);
        }
        self.close(&mut out);
        self.row = Row::default();
        if boundary == Boundary::End {
            self.run = false;
        }
        out
    }

    pub fn pause(&mut self, columns: usize) -> String {
        self.finish(columns, Boundary::Pause)
    }
}

#[cfg(test)]
mod tests {
    use super::Rail;
    use crate::chat_thinking::{ThinkingMode, Thought, ThoughtText};

    fn chunk(text: &str) -> Result<Thought, &'static str> {
        ThoughtText::parse(text).map(Thought::Chunk).ok_or("empty")
    }

    #[test]
    fn thinking_six_wrapped_rows_then_one_marker() -> Result<(), &'static str> {
        let mut rail = Rail::new(ThinkingMode::Preview);
        let mut out = rail.push(chunk("abcdefghij")?, 6);
        out.push_str(&rail.push(Thought::End, 6));
        out.push_str(&rail.push(chunk("kl")?, 6));
        out.push_str(&rail.push(Thought::End, 6));
        assert_eq!(
            out,
            "┄ thin\n  │ ab\n  │ cd\n  │ ef\n  │ gh\n  │ ij\n┄ thin\n  │ kl\n"
        );
        let more = rail.push(chunk("overflow")?, 6);
        assert_eq!(more, "  │ …\n");
        assert!(rail.push(chunk("ignored")?, 6).is_empty());
        assert!(rail.push(Thought::End, 6).is_empty());
        Ok(())
    }

    #[test]
    fn preview_blank_overflow_stays_capped_until_turn_reset() -> Result<(), &'static str> {
        let mut rail = Rail::new(ThinkingMode::Preview);
        let out = rail.push(chunk("one\ntwo\nthree\nfour\nfive\nsix\n\n\nmore")?, 80);
        assert_eq!(
            out,
            "┄ thinking\n  │ one\n  │ two\n  │ three\n  │ four\n  │ five\n  │ six\n  │ …\n"
        );
        assert!(rail.pause(80).is_empty());
        assert!(rail.push(chunk("hidden")?, 80).is_empty());
        assert!(rail.push(Thought::End, 80).is_empty());
        assert!(rail.push(chunk("still hidden")?, 80).is_empty());
        rail.reset();
        assert_eq!(rail.push(chunk("one")?, 80), "┄ thinking\n  │ one");
        assert_eq!(rail.pause(80), "\n");
        assert_eq!(
            rail.push(chunk("two\nthree\nfour\nfive\nsix")?, 80),
            "  │ two\n  │ three\n  │ four\n  │ five\n  │ six"
        );
        assert_eq!(rail.push(chunk("\nmore")?, 80), "\n  │ …\n");
        assert!(rail.push(chunk("hidden again")?, 80).is_empty());
        Ok(())
    }

    #[test]
    fn thinking_exact_fit_blank_and_literal_text() -> Result<(), &'static str> {
        let mut rail = Rail::new(ThinkingMode::Full);
        assert!(rail.push(chunk("  ")?, 40).is_empty());
        let mut out = rail.push(chunk("# a")?, 40);
        out.push_str(&rail.push(chunk("b [[Word]] ```")?, 40));
        out.push_str(&rail.push(Thought::End, 40));
        assert_eq!(out, "┄ thinking\n  │ # ab [[Word]] ```\n");
        let mut exact = Rail::new(ThinkingMode::Preview);
        let mut out = exact.push(chunk("a\nb\nc\nd\ne\nf\n")?, 40);
        out.push_str(&exact.push(Thought::End, 40));
        assert_eq!(
            out,
            "┄ thinking\n  │ a\n  │ b\n  │ c\n  │ d\n  │ e\n  │ f\n"
        );
        Ok(())
    }

    #[test]
    fn thinking_width_resize_off_and_full() -> Result<(), &'static str> {
        let mut full = Rail::new(ThinkingMode::Full);
        assert!(full.push(chunk("hidden")?, 4).is_empty());
        let mut out = full.push(chunk("界a")?, 7);
        out.push_str(&full.push(chunk("b")?, 6));
        out.push_str(&full.push(Thought::End, 6));
        assert_eq!(out, "┄ think\n  │ 界\n  │ ab\n");
        let mut off = Rail::new(ThinkingMode::Off);
        assert!(off.push(chunk("visible only when enabled")?, 80).is_empty());
        assert!(off.push(Thought::End, 80).is_empty());
        let mut full = Rail::new(ThinkingMode::Full);
        let out = full.push(chunk("1\n2\n3\n4\n5\n6\n7")?, 80);
        assert!(out.contains("  │ 7"));
        assert!(!out.contains('…'));
        Ok(())
    }

    #[test]
    fn a_split_word_moves_whole_before_end() -> Result<(), &'static str> {
        let mut rail = Rail::new(ThinkingMode::Full);
        assert_eq!(rail.push(chunk("red pl")?, 11), "┄ thinking\n  │ red");
        assert_eq!(rail.push(chunk("anet")?, 11), "\n  │ planet");
        assert_eq!(rail.push(Thought::End, 11), "\n");
        for split in 1.."red planet".len() {
            let mut rail = Rail::new(ThinkingMode::Full);
            let mut out = rail.push(chunk(&"red planet"[..split])?, 11);
            out.push_str(&rail.push(chunk(&"red planet"[split..])?, 11));
            out.push_str(&rail.push(Thought::End, 11));
            assert_eq!(out, "┄ thinking\n  │ red\n  │ planet\n", "split {split}");
        }
        Ok(())
    }

    #[test]
    fn breaking_spaces_do_not_spend_preview_rows() -> Result<(), &'static str> {
        let mut rail = Rail::new(ThinkingMode::Preview);
        let mut out = rail.push(chunk("a\nb\nc\nd\ne\nf     g")?, 9);
        out.push_str(&rail.push(Thought::End, 9));
        assert_eq!(
            out,
            "┄ thinkin\n  │ a\n  │ b\n  │ c\n  │ d\n  │ e\n  │ f\n  │ …\n"
        );
        assert!(rail.push(chunk("more")?, 9).is_empty());
        let mut exact = Rail::new(ThinkingMode::Preview);
        let mut out = exact.push(chunk("a\nb\nc\nd\ne\nf  gh")?, 9);
        out.push_str(&exact.push(Thought::End, 9));
        assert_eq!(
            out,
            "┄ thinkin\n  │ a\n  │ b\n  │ c\n  │ d\n  │ e\n  │ f  gh\n"
        );
        Ok(())
    }

    #[test]
    fn urls_and_hyphens_use_the_last_legal_break() -> Result<(), &'static str> {
        for (text, expected) in [
            ("abc/defgh", "┄ thinking\n  │ abc/\n  │ defgh\n"),
            ("abc-defgh", "┄ thinking\n  │ abc-\n  │ defgh\n"),
        ] {
            let mut rail = Rail::new(ThinkingMode::Full);
            let mut out = rail.push(chunk(text)?, 10);
            out.push_str(&rail.push(Thought::End, 10));
            assert_eq!(out, expected);
        }
        Ok(())
    }

    #[test]
    fn wide_clusters_survive_chunk_and_row_boundaries() -> Result<(), &'static str> {
        let mut rail = Rail::new(ThinkingMode::Full);
        let mut out = rail.push(chunk("a 👩‍💻b")?, 7);
        out.push_str(&rail.push(Thought::End, 7));
        assert_eq!(out, "┄ think\n  │ a\n  │ 👩‍💻b\n");
        let mut rail = Rail::new(ThinkingMode::Full);
        let mut out = rail.push(chunk("e")?, 5);
        out.push_str(&rail.push(chunk("\u{301}x")?, 5));
        out.push_str(&rail.push(Thought::End, 5));
        assert_eq!(out, format!("{:.5}\n  │ e\u{301}\n  │ x\n", "┄ thinking"));
        let mut rail = Rail::new(ThinkingMode::Full);
        let mut out = rail.push(chunk("a\u{a0}b")?, 6);
        out.push_str(&rail.push(Thought::End, 6));
        assert_eq!(out, "┄ thin\n  │ a\u{a0}\n  │ b\n");
        Ok(())
    }

    #[test]
    fn resize_refits_only_unpainted_text() -> Result<(), &'static str> {
        let mut rail = Rail::new(ThinkingMode::Full);
        assert_eq!(rail.push(chunk("abc d")?, 10), "┄ thinking\n  │ abc");
        assert_eq!(rail.push(Thought::End, 6), "\n  │ d\n");
        let mut rail = Rail::new(ThinkingMode::Full);
        assert_eq!(rail.push(chunk("abc")?, 7), "┄ think\n  │ abc");
        assert_eq!(rail.push(chunk("\nx")?, 6), "\n  │ x");
        let mut rail = Rail::new(ThinkingMode::Full);
        assert_eq!(rail.push(chunk("red pl")?, 11), "┄ thinking\n  │ red");
        assert!(rail.push(chunk("anet")?, 14).is_empty());
        assert_eq!(rail.push(Thought::End, 14), " planet\n");
        let mut rail = Rail::new(ThinkingMode::Full);
        assert_eq!(rail.push(chunk("abc")?, 7), "┄ think\n  │ abc");
        assert_eq!(rail.push(chunk("b")?, 6), "\n  │ b");
        assert_eq!(rail.push(Thought::End, 6), "\n");
        let mut rail = Rail::new(ThinkingMode::Full);
        assert_eq!(rail.push(chunk("red pl")?, 11), "┄ thinking\n  │ red");
        assert!(rail.push(chunk("ignored")?, 4).is_empty());
        assert_eq!(rail.push(chunk("anet")?, 11), "\n  │ planet");
        assert_eq!(rail.push(Thought::End, 11), "\n");
        let mut rail = Rail::new(ThinkingMode::Full);
        assert_eq!(rail.push(chunk("red pl")?, 11), "┄ thinking\n  │ red");
        assert_eq!(rail.push(Thought::End, 4), "\n");
        assert!(rail.push(Thought::End, 11).is_empty());
        Ok(())
    }

    #[test]
    fn end_flushes_a_partial_word_once() -> Result<(), &'static str> {
        let mut rail = Rail::new(ThinkingMode::Full);
        assert_eq!(rail.push(chunk("red pl")?, 20), "┄ thinking\n  │ red");
        assert_eq!(rail.push(Thought::End, 20), " pl\n");
        assert!(rail.push(Thought::End, 20).is_empty());
        Ok(())
    }

    #[test]
    fn grapheme_extensions_are_never_repainted_or_split() -> Result<(), &'static str> {
        let mut rail = Rail::new(ThinkingMode::Full);
        let mut out = rail.push(chunk("a1")?, 6);
        out.push_str(&rail.push(chunk("\u{fe0f}\u{20e3}b")?, 6));
        out.push_str(&rail.push(Thought::End, 6));
        assert_eq!(out, "┄ thin\n  │ a1\u{fe0f}\u{20e3}\n  │ b\n");
        for text in ["👩‍💻x", "❤\u{fe0f}x"] {
            let mut rail = Rail::new(ThinkingMode::Full);
            let mut out = rail.push(chunk(text)?, 5);
            out.push_str(&rail.push(Thought::End, 5));
            assert_eq!(out, format!("{:.5}\n  │ x\n", "┄ thinking"));
        }
        let text = "👩‍💻x";
        for split in text
            .char_indices()
            .map(|(split, _)| split)
            .filter(|split| *split > 0)
        {
            let mut rail = Rail::new(ThinkingMode::Full);
            let mut out = rail.push(chunk(&text[..split])?, 5);
            out.push_str(&rail.push(chunk(&text[split..])?, 5));
            out.push_str(&rail.push(Thought::End, 5));
            assert_eq!(out, format!("{:.5}\n  │ x\n", "┄ thinking"));
        }
        Ok(())
    }

    #[test]
    fn pause_refits_pending_text_after_shrink() -> Result<(), &'static str> {
        let mut rail = Rail::new(ThinkingMode::Full);
        assert_eq!(rail.push(chunk("red pl")?, 20), "┄ thinking\n  │ red");
        assert_eq!(rail.pause(7), "\n  │ pl\n");
        assert!(rail.pause(7).is_empty());
        Ok(())
    }

    #[test]
    fn pause_discards_pending_text_at_tiny_width() -> Result<(), &'static str> {
        let mut rail = Rail::new(ThinkingMode::Full);
        assert_eq!(rail.push(chunk("red pl")?, 20), "┄ thinking\n  │ red");
        assert_eq!(rail.pause(4), "\n");
        assert!(rail.pause(4).is_empty());
        Ok(())
    }

    #[test]
    fn pause_keeps_run_and_flushes_once() -> Result<(), &'static str> {
        let mut rail = Rail::new(ThinkingMode::Full);
        assert_eq!(rail.push(chunk("red pl")?, 20), "┄ thinking\n  │ red");
        assert_eq!(rail.pause(20), " pl\n");
        assert!(rail.pause(20).is_empty());
        assert_eq!(rail.push(chunk("anet")?, 20), "  │ anet");
        assert_eq!(rail.push(Thought::End, 20), "\n");
        assert!(rail.push(Thought::End, 20).is_empty());
        Ok(())
    }

    #[test]
    fn preview_pause_shrink_caps_once() -> Result<(), &'static str> {
        let mut rail = Rail::new(ThinkingMode::Preview);
        assert_eq!(
            rail.push(chunk("a\nb\nc\nd\ne\nred pl")?, 20),
            "┄ thinking\n  │ a\n  │ b\n  │ c\n  │ d\n  │ e\n  │ red"
        );
        assert_eq!(rail.pause(7), "\n  │ …\n");
        assert!(rail.pause(7).is_empty());
        assert!(rail.push(chunk("hidden")?, 20).is_empty());
        assert!(rail.push(Thought::End, 20).is_empty());
        Ok(())
    }

    #[test]
    fn recovery_flushes_pending_text_and_preserves_blank_lines() -> Result<(), &'static str> {
        let mut rail = Rail::new(ThinkingMode::Full);
        assert_eq!(rail.push(chunk("red pl")?, 20), "┄ thinking\n  │ red");
        assert!(rail.push(chunk("ignored")?, 4).is_empty());
        assert_eq!(rail.pause(20), " pl\n");
        assert_eq!(
            rail.push(chunk("abcdef\n\nx")?, 7),
            "  │ abc\n  │ def\n  │ \n  │ x"
        );
        assert_eq!(rail.push(Thought::End, 7), "\n");
        Ok(())
    }
}
