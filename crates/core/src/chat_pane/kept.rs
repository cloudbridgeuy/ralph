use super::wrap_rows;
use std::collections::VecDeque;

const CAP: usize = 100;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Kept {
    texts: VecDeque<String>,
    unread: usize,
    open: bool,
    extra: Option<String>,
    from_bottom: usize,
}

impl Kept {
    pub fn push(&mut self, text: String) {
        if self.texts.len() == CAP {
            self.texts.pop_front();
        }
        self.texts.push_back(text);
        if !self.open || self.from_bottom != 0 {
            self.unread = (self.unread + 1).min(CAP);
        }
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.texts.iter().map(String::as_str)
    }

    pub fn unread(&self) -> usize {
        self.unread
    }

    pub fn mark_read(&mut self) -> bool {
        let unread = self.unread;
        self.unread = 0;
        unread != 0
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, extra: Option<String>) {
        self.mark_read();
        self.open = true;
        self.extra = extra;
        self.from_bottom = 0;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.extra = None;
        self.from_bottom = 0;
    }

    pub fn rows(&self, columns: u16, height: u16) -> Vec<String> {
        let limit = usize::from(height).saturating_add(self.from_bottom);
        let mut rows: Vec<String> = self
            .iter()
            .chain(self.extra.as_deref())
            .rev()
            .flat_map(|text| wrap_rows(text, columns).into_iter().rev())
            .take(limit)
            .collect();
        let offset = self
            .from_bottom
            .min(rows.len().saturating_sub(usize::from(height)));
        rows.drain(..offset);
        rows.reverse();
        rows
    }

    pub fn scroll(&mut self, delta: isize, columns: u16, height: u16) {
        let count: usize = self
            .iter()
            .chain(self.extra.as_deref())
            .map(|text| wrap_rows(text, columns).len())
            .sum();
        let max = count.saturating_sub(usize::from(height));
        self.from_bottom = self
            .from_bottom
            .min(max)
            .saturating_add_signed(delta.saturating_neg())
            .min(max);
        if self.open && self.from_bottom == 0 {
            self.mark_read();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_scrolls_and_clamps_after_resize() {
        let mut kept = Kept::default();
        kept.push("one\ntwo\nthree\nfour".into());
        kept.open(None);
        assert_eq!(kept.rows(80, 2), ["three", "four"]);
        kept.scroll(-1, 80, 2);
        assert_eq!(kept.rows(80, 2), ["two", "three"]);
        kept.scroll(-10, 80, 2);
        assert_eq!(kept.rows(80, 2), ["one", "two"]);
        assert_eq!(kept.rows(80, 3), ["one", "two", "three"]);
        kept.scroll(10, 80, 3);
        assert_eq!(kept.rows(80, 3), ["two", "three", "four"]);
        assert_eq!(kept.unread(), 0);
    }

    #[test]
    fn opening_marks_read_and_info_is_transient() {
        let mut kept = Kept::default();
        kept.push("first".into());
        kept.open(Some("info".into()));
        assert_eq!(kept.unread(), 0);
        assert_eq!(kept.rows(80, 4), ["first", "info"]);
        kept.push("question".into());
        assert_eq!(kept.unread(), 0);
        kept.close();
        kept.open(None);
        assert_eq!(kept.rows(80, 4), ["first", "question"]);
    }

    #[test]
    fn scrolling_after_resize_clamps_before_moving() {
        let mut kept = Kept::default();
        kept.push("one\ntwo\nthree\nfour".into());
        kept.open(None);
        kept.scroll(-10, 80, 1);
        kept.scroll(1, 80, 3);
        assert_eq!(kept.rows(80, 3), ["two", "three", "four"]);
    }
    #[test]
    fn returning_to_the_end_marks_new_notices_read() {
        let mut kept = Kept::default();
        kept.push("first".into());
        kept.push("second".into());
        kept.open(None);
        kept.scroll(-1, 80, 1);
        kept.push("third".into());
        assert_eq!(kept.unread(), 1);
        kept.scroll(10, 80, 1);
        assert_eq!(kept.rows(80, 1), ["third"]);
        assert_eq!(kept.unread(), 0);
    }
}
