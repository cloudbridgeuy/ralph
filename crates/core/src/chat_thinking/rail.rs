use unicode_width::UnicodeWidthChar;

use super::{ThinkingMode, Thought};

pub struct Rail {
    mode: ThinkingMode,
    rows: u8,
    run: bool,
    row: bool,
    cells: usize,
    spaces: usize,
    capped: bool,
}

impl Rail {
    pub fn new(mode: ThinkingMode) -> Self {
        Self {
            mode,
            rows: 0,
            run: false,
            row: false,
            cells: 0,
            spaces: 0,
            capped: false,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.mode);
    }

    pub fn push(&mut self, input: Thought, columns: usize) -> String {
        let Thought::Chunk(text) = input else {
            return self.end();
        };
        let mut out = String::new();
        if self.mode == ThinkingMode::Off || columns < 5 || self.capped {
            return out;
        }
        let width = columns - 4;
        if self.row && self.cells > width {
            self.pause_into(&mut out);
        }
        for ch in text.as_str().chars() {
            if ch == ' ' {
                if self.row {
                    self.spaces += 1;
                }
            } else if ch == '\n' {
                self.spaces = 0;
                if !self.row && self.run && !self.open(&mut out, columns) {
                    break;
                }
                self.pause_into(&mut out);
            } else {
                let cells = UnicodeWidthChar::width(ch).unwrap_or(0);
                if cells > width {
                    continue;
                }
                if !self.row && !self.open(&mut out, columns) {
                    break;
                }
                while self.spaces > 0 {
                    if self.cells == width && !self.next_row(&mut out, columns) {
                        return out;
                    }
                    out.push(' ');
                    self.cells += 1;
                    self.spaces -= 1;
                }
                if self.cells + cells > width && !self.next_row(&mut out, columns) {
                    break;
                }
                out.push(ch);
                self.cells += cells;
            }
        }
        out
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
        self.row = true;
        self.cells = 0;
        self.rows = self.rows.saturating_add(1);
        true
    }

    fn next_row(&mut self, out: &mut String, columns: usize) -> bool {
        self.pause_into(out);
        self.open(out, columns)
    }

    fn pause_into(&mut self, out: &mut String) {
        if self.row {
            out.push('\n');
            self.row = false;
            self.cells = 0;
        }
    }

    pub fn pause(&mut self) -> String {
        let mut out = String::new();
        self.pause_into(&mut out);
        out
    }

    fn end(&mut self) -> String {
        let out = self.pause();
        self.run = false;
        self.spaces = 0;
        out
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
        assert!(rail.pause().is_empty());
        assert!(rail.push(chunk("hidden")?, 80).is_empty());
        assert!(rail.push(Thought::End, 80).is_empty());
        assert!(rail.push(chunk("still hidden")?, 80).is_empty());
        rail.reset();
        assert_eq!(rail.push(chunk("one")?, 80), "┄ thinking\n  │ one");
        assert_eq!(rail.pause(), "\n");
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
        assert_eq!(out, "┄ think\n  │ 界a\n  │ b\n");
        let mut off = Rail::new(ThinkingMode::Off);
        assert!(off.push(chunk("visible only when enabled")?, 80).is_empty());
        assert!(off.push(Thought::End, 80).is_empty());
        let mut full = Rail::new(ThinkingMode::Full);
        let out = full.push(chunk("1\n2\n3\n4\n5\n6\n7")?, 80);
        assert!(out.contains("  │ 7"));
        assert!(!out.contains('…'));
        Ok(())
    }
}
