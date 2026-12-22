use crate::chat_draft::Draft;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vertical {
    Move(usize),
    Recall,
}

impl Vertical {
    pub fn up(row: usize) -> Self {
        row.checked_sub(1).map_or(Self::Recall, Self::Move)
    }

    pub fn down(row: usize, last_row: usize) -> Option<Self> {
        match row.cmp(&last_row) {
            std::cmp::Ordering::Less => Some(Self::Move(row + 1)),
            std::cmp::Ordering::Equal => Some(Self::Recall),
            std::cmp::Ordering::Greater => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Swap {
    Keep,
    Put(Draft),
    Clear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recall {
    entries: Vec<Draft>,
    at: Option<usize>,
    held: Option<Draft>,
}

impl Recall {
    pub fn new(lines: Vec<String>) -> Self {
        Self {
            entries: lines.iter().filter_map(|line| Draft::parse(line)).collect(),
            at: None,
            held: None,
        }
    }

    pub fn up(&mut self, draft: &str, cursor_row: usize) -> Swap {
        let next = match self.at {
            None => self.entries.len().checked_sub(1),
            Some(at) => at.checked_sub(1),
        };
        let Some(next) = next.filter(|_| Vertical::up(cursor_row) == Vertical::Recall) else {
            return Swap::Keep;
        };
        if self.at.is_none() {
            self.held = Draft::parse(draft);
        }
        self.at = Some(next);
        Swap::Put(self.entries[next].clone())
    }

    pub fn down(&mut self, cursor_row: usize, last_row: usize) -> Swap {
        let Some(at) = self
            .at
            .filter(|_| Vertical::down(cursor_row, last_row) == Some(Vertical::Recall))
        else {
            return Swap::Keep;
        };
        if let Some(entry) = self.entries.get(at + 1) {
            self.at = Some(at + 1);
            return Swap::Put(entry.clone());
        }
        self.at = None;
        self.held.take().map_or(Swap::Clear, Swap::Put)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(text: &str) -> Draft {
        Draft::parse(text).unwrap()
    }

    fn recall(lines: &[&str]) -> Recall {
        Recall::new(lines.iter().map(|line| line.to_string()).collect())
    }

    #[test]
    fn up_on_the_first_row_recalls_the_last_sent_draft() {
        let mut history = recall(&["one", "", "two"]);
        assert_eq!(history.up("", 0), Swap::Put(draft("two")));
        assert_eq!(history.up("", 0), Swap::Put(draft("one")));
        assert_eq!(history.up("", 0), Swap::Keep);
    }

    #[test]
    fn up_inside_a_multi_line_draft_moves_the_cursor_not_the_history() {
        let mut history = recall(&["one"]);
        assert_eq!(history.up("a\nb", 1), Swap::Keep);
        assert_eq!(history.up("a\nb", 0), Swap::Put(draft("one")));
    }

    #[test]
    fn up_with_no_history_keeps_the_draft() {
        assert_eq!(recall(&[]).up("typed", 0), Swap::Keep);
    }

    #[test]
    fn down_past_the_newest_entry_gives_back_the_draft_in_hand() {
        let mut history = recall(&["one", "two"]);
        history.up("typed", 0);
        history.up("typed", 0);
        assert_eq!(history.down(0, 0), Swap::Put(draft("two")));
        assert_eq!(history.down(0, 0), Swap::Put(draft("typed")));
        assert_eq!(history.down(0, 0), Swap::Keep);
    }

    #[test]
    fn down_past_the_newest_entry_clears_a_blank_draft_in_hand() {
        let mut history = recall(&["one"]);
        history.up("  ", 0);
        assert_eq!(history.down(0, 0), Swap::Clear);
    }

    #[test]
    fn down_before_the_last_row_moves_the_cursor_not_the_history() {
        let mut history = recall(&["one"]);
        history.up("", 0);
        assert_eq!(history.down(0, 1), Swap::Keep);
    }
}
