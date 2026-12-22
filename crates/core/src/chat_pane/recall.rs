use super::{SearchAction, SearchKey};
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
    Restore(String),
    Clear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Search {
    query: String,
    hit: Option<usize>,
}

impl Search {
    fn refresh(&mut self, entries: &[Draft]) {
        self.hit = entries
            .iter()
            .rposition(|entry| entry.as_str().contains(&self.query));
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recall {
    entries: Vec<Draft>,
    at: Option<usize>,
    held: Option<String>,
    prefix: Option<String>,
    search: Option<Search>,
}

impl Recall {
    pub fn new(lines: Vec<String>) -> Self {
        Self {
            entries: lines.iter().filter_map(|line| Draft::parse(line)).collect(),
            at: None,
            held: None,
            prefix: None,
            search: None,
        }
    }

    pub fn up(&mut self, draft: &str, cursor_row: usize) -> Swap {
        self.walk_up(draft, cursor_row, false)
    }

    pub fn up_at_end(&mut self, draft: &str, cursor_row: usize) -> Swap {
        self.walk_up(draft, cursor_row, true)
    }

    fn walk_up(&mut self, draft: &str, cursor_row: usize, prefix: bool) -> Swap {
        if Vertical::up(cursor_row) != Vertical::Recall {
            return Swap::Keep;
        }
        if self.at.is_none() {
            self.prefix = (prefix
                && !draft.is_empty()
                && self
                    .entries
                    .iter()
                    .any(|entry| entry.as_str().starts_with(draft)))
            .then(|| draft.to_string());
        }
        let end = self.at.unwrap_or(self.entries.len());
        let next = (0..end).rev().find(|&i| {
            self.prefix
                .as_ref()
                .is_none_or(|prefix| self.entries[i].as_str().starts_with(prefix))
        });
        let Some(next) = next else {
            return Swap::Keep;
        };
        if self.at.is_none() {
            self.held = Some(draft.to_string());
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
        if let Some(next) = (at + 1..self.entries.len()).find(|&i| {
            self.prefix
                .as_ref()
                .is_none_or(|prefix| self.entries[i].as_str().starts_with(prefix))
        }) {
            self.at = Some(next);
            return Swap::Put(self.entries[next].clone());
        }
        self.at = None;
        self.prefix = None;
        match self.held.take() {
            None => Swap::Clear,
            Some(text) if !text.contains('\n') && text.trim().is_empty() => Swap::Clear,
            Some(text) => match Draft::parse(&text) {
                Some(draft) if draft.as_str() == text => Swap::Put(draft),
                _ => Swap::Restore(text),
            },
        }
    }

    pub fn end_walk(&mut self) {
        self.at = None;
        self.held = None;
        self.prefix = None;
    }

    pub fn held(&self) -> Option<&str> {
        self.held.as_deref()
    }

    pub fn edited(&mut self, text: &str) {
        if self.at.is_some_and(|at| self.entries[at].as_str() != text) {
            self.end_walk();
        }
    }

    pub fn record(&mut self, line: &str) {
        if let Some(draft) = Draft::parse(line) {
            self.entries.push(draft);
        }
        self.end_walk();
    }

    pub fn switch_thread(&mut self) {
        self.entries.clear();
        self.end_walk();
        self.search = None;
    }

    pub fn load(&mut self, lines: Vec<String>) {
        *self = Self::new(lines);
    }

    pub fn preview(&self) -> Option<(&str, Option<&str>)> {
        self.search.as_ref().map(|search| {
            (
                search.query.as_str(),
                search.hit.map(|i| self.entries[i].as_str()),
            )
        })
    }

    pub fn paste_query(&mut self, text: &str) -> bool {
        let Some(search) = &mut self.search else {
            return false;
        };
        search.query.push_str(text);
        search.refresh(&self.entries);
        true
    }

    pub fn search(&mut self, key: SearchKey) -> SearchAction {
        let Some(mut search) = self.search.take() else {
            if key != SearchKey::Open {
                return SearchAction::Pass;
            }
            self.search = Some(Search {
                query: String::new(),
                hit: self.entries.len().checked_sub(1),
            });
            return SearchAction::Consumed;
        };
        match key {
            SearchKey::Cancel => return SearchAction::Cancel,
            SearchKey::Accept => {
                if let Some(hit) = search.hit {
                    let text = self.entries[hit].as_str().to_string();
                    self.end_walk();
                    return SearchAction::Accept(text);
                }
            }
            SearchKey::Type(ch) => search.query.push(ch),
            SearchKey::Backspace => {
                search.query.pop();
            }
            SearchKey::Open | SearchKey::Older => {
                if let Some(hit) = search.hit {
                    search.hit = (0..hit)
                        .rev()
                        .find(|&i| self.entries[i].as_str().contains(&search.query))
                        .or(Some(hit));
                }
            }
            SearchKey::Newer => {
                if let Some(hit) = search.hit {
                    search.hit = (hit + 1..self.entries.len())
                        .find(|&i| self.entries[i].as_str().contains(&search.query))
                        .or(Some(hit));
                }
            }
            SearchKey::Other => {}
        }
        if matches!(key, SearchKey::Type(_) | SearchKey::Backspace) {
            search.refresh(&self.entries);
        }
        self.search = Some(search);
        SearchAction::Consumed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_pane::{SearchAction, SearchKey};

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

    #[test]
    fn history3_search_traversal_query_and_accept() {
        let mut history = recall(&["alpha one", "beta", "alpha two"]);
        assert_eq!(history.search(SearchKey::Open), SearchAction::Consumed);
        assert_eq!(history.preview(), Some(("", Some("alpha two"))));
        assert_eq!(history.search(SearchKey::Type('a')), SearchAction::Consumed);
        assert_eq!(history.preview(), Some(("a", Some("alpha two"))));
        assert_eq!(history.search(SearchKey::Older), SearchAction::Consumed);
        assert_eq!(history.preview(), Some(("a", Some("beta"))));
        assert_eq!(history.search(SearchKey::Open), SearchAction::Consumed);
        assert_eq!(history.preview(), Some(("a", Some("alpha one"))));
        history.search(SearchKey::Older);
        assert_eq!(history.preview(), Some(("a", Some("alpha one"))));
        history.search(SearchKey::Newer);
        assert_eq!(history.preview(), Some(("a", Some("beta"))));
        history.search(SearchKey::Newer);
        history.search(SearchKey::Newer);
        assert_eq!(history.preview(), Some(("a", Some("alpha two"))));
        history.search(SearchKey::Type('l'));
        assert_eq!(history.preview(), Some(("al", Some("alpha two"))));
        history.search(SearchKey::Older);
        history.search(SearchKey::Backspace);
        assert_eq!(history.preview(), Some(("a", Some("alpha two"))));
        assert_eq!(
            history.search(SearchKey::Accept),
            SearchAction::Accept("alpha two".to_string())
        );
        assert_eq!(history.preview(), None);
    }

    #[test]
    fn history3_miss_and_cancel() {
        let mut history = recall(&["alpha"]);
        assert_eq!(history.search(SearchKey::Other), SearchAction::Pass);
        history.search(SearchKey::Open);
        history.search(SearchKey::Type('z'));
        assert_eq!(history.preview(), Some(("z", None)));
        assert_eq!(history.search(SearchKey::Accept), SearchAction::Consumed);
        assert_eq!(history.preview(), Some(("z", None)));
        assert_eq!(history.search(SearchKey::Other), SearchAction::Consumed);
        assert_eq!(history.search(SearchKey::Cancel), SearchAction::Cancel);
        assert_eq!(history.preview(), None);
        assert_eq!(history.search(SearchKey::Other), SearchAction::Pass);
    }

    #[test]
    fn history3_thread_switch_discards_search_and_held_draft() {
        let mut history = recall(&["old secret"]);
        assert_eq!(history.up("held secret", 0), Swap::Put(draft("old secret")));
        history.search(SearchKey::Open);
        history.search(SearchKey::Type('s'));
        assert_eq!(history.preview(), Some(("s", Some("old secret"))));
        history.switch_thread();
        assert_eq!(history.preview(), None);
        assert_eq!(history.up("new draft", 0), Swap::Keep);
        assert_eq!(history.down(0, 0), Swap::Keep);
        history.search(SearchKey::Open);
        assert_eq!(history.preview(), Some(("", None)));
        history.search(SearchKey::Cancel);
        history.load(vec!["new entry".to_string()]);
        assert_eq!(history.preview(), None);
        history.search(SearchKey::Open);
        assert_eq!(history.preview(), Some(("", Some("new entry"))));
        history.search(SearchKey::Cancel);
        assert_eq!(history.up("new draft", 0), Swap::Put(draft("new entry")));
        assert_eq!(history.down(0, 0), Swap::Put(draft("new draft")));
    }

    #[test]
    fn history3_all_key_sequences_through_length_five() {
        for length in 0..=5 {
            for mut sequence in 0..9usize.pow(length) {
                let mut history = recall(&["alpha", "beta"]);
                for _ in 0..length {
                    let key = sequence % 9;
                    sequence /= 9;
                    let before = history
                        .preview()
                        .map(|(query, hit)| (query.to_string(), hit.map(str::to_string)));
                    let event = match key {
                        0 => SearchKey::Open,
                        1 => SearchKey::Older,
                        2 => SearchKey::Newer,
                        3 => SearchKey::Type('a'),
                        4 => SearchKey::Type('z'),
                        5 => SearchKey::Backspace,
                        6 => SearchKey::Accept,
                        7 => SearchKey::Cancel,
                        _ => SearchKey::Other,
                    };
                    let action = history.search(event);
                    match (before.as_ref(), key) {
                        (None, 0) => assert_eq!(action, SearchAction::Consumed),
                        (None, _) => assert_eq!(action, SearchAction::Pass),
                        (Some((_, Some(hit))), 6) => {
                            assert_eq!(action, SearchAction::Accept(hit.clone()));
                            assert_eq!(history.preview(), None);
                        }
                        (Some((_, None)), 6) => {
                            assert_eq!(action, SearchAction::Consumed);
                            assert!(history.preview().is_some());
                        }
                        (Some(_), 7) => {
                            assert_eq!(action, SearchAction::Cancel);
                            assert_eq!(history.preview(), None);
                        }
                        (Some(_), _) => assert_eq!(action, SearchAction::Consumed),
                    }
                    if let Some((query, Some(hit))) = history.preview() {
                        assert!(["alpha", "beta"].contains(&hit));
                        assert!(hit.contains(query));
                    }
                }
            }
        }
    }
}
