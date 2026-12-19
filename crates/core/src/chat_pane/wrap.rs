use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub fn wrap_rows(text: &str, columns: u16) -> Vec<String> {
    let columns = usize::from(columns.max(1));
    text.lines()
        .flat_map(|line| wrap_line(line, columns))
        .collect()
}

fn wrap_line(line: &str, columns: usize) -> Vec<String> {
    if line.width() <= columns {
        return vec![line.to_string()];
    }
    let mut rows = Vec::new();
    let mut row = String::new();
    for piece in line
        .split_whitespace()
        .flat_map(|word| pieces(word, columns))
    {
        if !row.is_empty() && row.width() + 1 + piece.width() > columns {
            rows.push(std::mem::take(&mut row));
        }
        if !row.is_empty() {
            row.push(' ');
        }
        row.push_str(&piece);
    }
    rows.push(row);
    rows
}

fn pieces(word: &str, columns: usize) -> Vec<String> {
    let mut pieces = vec![String::new()];
    let mut used = 0;
    for ch in word.chars() {
        let width = ch.width().unwrap_or(0);
        if used + width > columns && used > 0 {
            pieces.push(String::new());
            used = 0;
        }
        used += width;
        if let Some(piece) = pieces.last_mut() {
            piece.push(ch);
        }
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_line_stays_one_row() {
        assert_eq!(wrap_rows("no threads", 80), ["no threads"]);
    }

    #[test]
    fn a_long_line_breaks_between_words_within_the_width() {
        let rows = wrap_rows("aaa bbb ccc ddd", 8);
        assert_eq!(rows, ["aaa bbb", "ccc ddd"]);
    }

    #[test]
    fn a_word_wider_than_the_pane_breaks_inside_the_word() {
        let rows = wrap_rows("abcdefghij", 4);
        assert_eq!(rows, ["abcd", "efgh", "ij"]);
    }

    #[test]
    fn every_row_fits_and_no_text_is_lost() {
        let text = "┌──┐ wide ✓ words and a verylongwordthatkeepsgoing\n\nend";
        let rows = wrap_rows(text, 7);
        assert!(rows.iter().all(|row| row.width() <= 7), "{rows:?}");
        let kept: String = rows.concat().split_whitespace().collect();
        let given: String = text.split_whitespace().collect();
        assert_eq!(kept, given);
        assert!(rows.contains(&String::new()));
    }
}
