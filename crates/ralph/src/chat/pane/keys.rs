#[path = "reader.rs"]
pub(super) mod reader;

use super::input::Input;
use crossterm::event::KeyEvent;
use ralph_core::chat_pane::Recall;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyRoute {
    None,
    Submit,
    Interrupt,
    Eof,
    OpenEditor,
    PasteImage,
    Complete,
    DismissToast,
}

pub(super) fn read_key(
    pane: &mut ralph_core::chat_pane::Pane,
    recall: &mut Recall,
    key: KeyEvent,
) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};

    if key.code == KeyCode::Char('t') && key.modifiers.contains(KeyModifiers::CONTROL) {
        recall.search(ralph_core::chat_pane::SearchKey::Cancel);
    }
    reader::key(pane, key)
}

pub(super) fn dispatch(input: &mut Input, recall: &mut Recall, key: KeyEvent) -> KeyRoute {
    use crossterm::event::{KeyCode, KeyModifiers};
    use ralph_core::chat_edit_mode::PromptMode;
    use ralph_core::chat_pane::{SearchAction, SearchKey};

    let search_key = match (key.code, key.modifiers) {
        (KeyCode::Char('r'), KeyModifiers::CONTROL) => SearchKey::Open,
        (KeyCode::Up, KeyModifiers::NONE) => SearchKey::Older,
        (KeyCode::Down, KeyModifiers::NONE) => SearchKey::Newer,
        (KeyCode::Backspace, KeyModifiers::NONE) => SearchKey::Backspace,
        (KeyCode::Enter, KeyModifiers::NONE) => SearchKey::Accept,
        (KeyCode::Esc, KeyModifiers::NONE) | (KeyCode::Char('c'), KeyModifiers::CONTROL) => {
            SearchKey::Cancel
        }
        (KeyCode::Char(ch), modifiers)
            if modifiers == KeyModifiers::NONE || modifiers == KeyModifiers::SHIFT =>
        {
            SearchKey::Type(ch)
        }
        _ => SearchKey::Other,
    };
    if matches!(search_key, SearchKey::Open)
        && recall.preview().is_none()
        && input.mode() == PromptMode::Emacs
    {
        input.key(key, recall);
    }
    match recall.search(search_key) {
        SearchAction::Consumed => return KeyRoute::None,
        SearchAction::Accept(text) => {
            input.replace_history(&text);
            return KeyRoute::None;
        }
        SearchAction::Cancel => {
            if key.code == KeyCode::Esc && input.mode() != PromptMode::Emacs {
                input.key(key, recall);
            }
            return KeyRoute::None;
        }
        SearchAction::Pass => {}
    }
    let before_mode = input.mode();
    let route = input.key(key, recall);
    if before_mode == PromptMode::ViNormal
        && key.code == KeyCode::Char('?')
        && input.mode() == PromptMode::ViInsert
    {
        recall.search(SearchKey::Open);
        return KeyRoute::None;
    }
    recall.edited(input.text());
    route
}

pub(super) fn paste_text(input: &mut Input, recall: &mut Recall, text: &str) {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    if !recall.paste_query(&text) {
        input.insert(&text);
        recall.edited(input.text());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyModifiers};
    use ralph_core::chat_edit_mode::{EditMode, PromptMode};

    fn key(
        input: &mut Input,
        recall: &mut Recall,
        code: KeyCode,
        modifiers: KeyModifiers,
    ) -> KeyRoute {
        dispatch(input, recall, KeyEvent::new(code, modifiers))
    }

    fn chars(input: &mut Input, recall: &mut Recall, text: &str) {
        for ch in text.chars() {
            key(
                input,
                recall,
                KeyCode::Char(ch),
                if ch.is_ascii_uppercase() {
                    KeyModifiers::SHIFT
                } else {
                    KeyModifiers::NONE
                },
            );
        }
    }

    fn press(input: &mut Input, recall: &mut Recall, code: KeyCode) -> KeyRoute {
        key(input, recall, code, KeyModifiers::NONE)
    }

    fn ctrl(input: &mut Input, recall: &mut Recall, ch: char) -> KeyRoute {
        key(input, recall, KeyCode::Char(ch), KeyModifiers::CONTROL)
    }

    fn normal(text: &str) -> (Input, Recall) {
        let mut input = Input::new(EditMode::Vi);
        let mut recall = Recall::new(vec![]);
        chars(&mut input, &mut recall, text);
        press(&mut input, &mut recall, KeyCode::Esc);
        (input, recall)
    }

    #[test]
    fn routes_host_keys_and_edits_newlines() {
        let mut input = Input::new(EditMode::Emacs);
        let mut recall = Recall::new(vec![]);
        assert_eq!(
            press(&mut input, &mut recall, KeyCode::Esc),
            KeyRoute::DismissToast
        );
        assert_eq!(ctrl(&mut input, &mut recall, 'g'), KeyRoute::OpenEditor);
        assert_eq!(ctrl(&mut input, &mut recall, 'v'), KeyRoute::PasteImage);
        assert_eq!(
            press(&mut input, &mut recall, KeyCode::Tab),
            KeyRoute::Complete
        );
        chars(&mut input, &mut recall, "ab");
        ctrl(&mut input, &mut recall, 'j');
        chars(&mut input, &mut recall, "c");
        assert_eq!(input.text(), "ab\nc");
        assert_eq!(ctrl(&mut input, &mut recall, 'c'), KeyRoute::Interrupt);
    }

    #[test]
    fn emacs_escape_and_cut_reset() {
        let mut input = Input::new(EditMode::Emacs);
        let mut recall = Recall::new(vec![]);
        chars(&mut input, &mut recall, "abc");
        press(&mut input, &mut recall, KeyCode::Left);
        ctrl(&mut input, &mut recall, 'u');
        assert_eq!(input.text(), "c");
        press(&mut input, &mut recall, KeyCode::Esc);
        input.insert("x");
        press(&mut input, &mut recall, KeyCode::Esc);
        assert!(!input.text().is_empty());
        press(&mut input, &mut recall, KeyCode::Esc);
        assert_eq!(input.text(), "");
        assert_eq!(ctrl(&mut input, &mut recall, 'd'), KeyRoute::Eof);
    }

    #[test]
    fn vi_operators_objects_and_registers() {
        let (mut input, mut recall) = normal("one two three four five six seven");
        chars(&mut input, &mut recall, "02d3w");
        assert_eq!(input.text(), "seven");
        input.reset("abc");
        press(&mut input, &mut recall, KeyCode::Esc);
        chars(&mut input, &mut recall, "yyP");
        assert_eq!(input.text(), "abc\nabc");
        input.reset("say \"hello\" now");
        press(&mut input, &mut recall, KeyCode::Esc);
        chars(&mut input, &mut recall, "0f\"ci\"new");
        assert_eq!(input.text(), "say \"new\" now");
    }

    #[test]
    fn vi_find_replace_invalid_visual_and_undo() {
        let (mut input, mut recall) = normal("axxbx");
        chars(&mut input, &mut recall, "0fx;rv");
        assert_eq!(input.text(), "axvbx");
        chars(&mut input, &mut recall, "u");
        assert_eq!(input.text(), "axxbx");
        chars(&mut input, &mut recall, "0vzx");
        assert_eq!(input.mode(), PromptMode::ViNormal);
        assert_eq!(input.text(), "xxbx");
    }

    #[test]
    fn vi_unicode_and_vertical_clamp() {
        let (mut input, mut recall) = normal("éclair");
        input.reset("éclair\nx\nhello");
        press(&mut input, &mut recall, KeyCode::Esc);
        chars(&mut input, &mut recall, "gg$jj0r界");
        assert_eq!(input.text(), "éclair\nx\n界ello");
        assert_eq!(input.mode(), PromptMode::ViNormal);
    }

    #[test]
    fn arrows_move_before_history_and_restore_draft() {
        let mut input = Input::new(EditMode::Emacs);
        let mut recall = Recall::new(vec!["old".into()]);
        chars(&mut input, &mut recall, "a");
        ctrl(&mut input, &mut recall, 'j');
        chars(&mut input, &mut recall, "b");
        press(&mut input, &mut recall, KeyCode::Up);
        chars(&mut input, &mut recall, "x");
        assert_eq!(input.text(), "ax\nb");
        press(&mut input, &mut recall, KeyCode::Up);
        assert_eq!(input.text(), "old");
        press(&mut input, &mut recall, KeyCode::Down);
        assert_eq!(input.text(), "ax\nb");
    }

    #[test]
    fn projection_selection_and_replacement_reset() {
        let mut input = Input::new(EditMode::Emacs);
        let mut recall = Recall::new(vec![]);
        input.reset("éx\n");
        assert_eq!(input.view().lines(), ["éx", ""]);
        assert_eq!(input.view().cursor(), (1, 0));
        input.reset("éx");
        assert_eq!(input.view().cursor(), (0, 2));
        key(&mut input, &mut recall, KeyCode::Left, KeyModifiers::SHIFT);
        chars(&mut input, &mut recall, "!");
        assert_eq!(input.text(), "é!");
        input.reset("replacement");
        input.insert(" distinct");
        ctrl(&mut input, &mut recall, 'z');
        assert_eq!(input.text(), "replacement");
    }

    #[test]
    fn history3_search_repeats_and_accepts_without_submit() {
        let mut input = Input::new(EditMode::Emacs);
        let mut recall = Recall::new(vec!["old needle".into(), "new needle".into()]);
        input.insert("draft");
        input.insert(" extra");
        ctrl(&mut input, &mut recall, 'z');
        ctrl(&mut input, &mut recall, 'r');
        assert_eq!(input.text(), "draft");
        chars(&mut input, &mut recall, "needle");
        ctrl(&mut input, &mut recall, 'r');
        press(&mut input, &mut recall, KeyCode::Down);
        press(&mut input, &mut recall, KeyCode::Up);
        assert_eq!(
            press(&mut input, &mut recall, KeyCode::Enter),
            KeyRoute::None
        );
        assert_eq!(input.text(), "old needle");
    }

    #[test]
    fn history3_cancel_restores_draft_caret_and_escape_state() {
        let mut input = Input::new(EditMode::Emacs);
        let mut recall = Recall::new(vec!["needle".into()]);
        input.insert("abcd");
        press(&mut input, &mut recall, KeyCode::Left);
        press(&mut input, &mut recall, KeyCode::Left);
        ctrl(&mut input, &mut recall, 'r');
        chars(&mut input, &mut recall, "needle");
        press(&mut input, &mut recall, KeyCode::Esc);
        assert_eq!(input.text(), "abcd");
        press(&mut input, &mut recall, KeyCode::Esc);
        chars(&mut input, &mut recall, "X");
        assert_eq!(input.text(), "abXcd");
    }

    #[test]
    fn history3_miss_enter_is_consumed_and_backspace_recovers() {
        let mut input = Input::new(EditMode::Emacs);
        let mut recall = Recall::new(vec!["old needle".into(), "new needle".into()]);
        ctrl(&mut input, &mut recall, 'r');
        chars(&mut input, &mut recall, "needlex");
        assert_eq!(
            press(&mut input, &mut recall, KeyCode::Enter),
            KeyRoute::None
        );
        press(&mut input, &mut recall, KeyCode::Backspace);
        assert_eq!(
            press(&mut input, &mut recall, KeyCode::Enter),
            KeyRoute::None
        );
        assert_eq!(input.text(), "new needle");
    }

    #[test]
    fn history3_prefix_walk_skips_unrelated_and_restores_prefix() {
        let mut input = Input::new(EditMode::Emacs);
        let mut recall = Recall::new(vec!["pre old".into(), "other".into(), "pre new".into()]);
        chars(&mut input, &mut recall, "pre");
        press(&mut input, &mut recall, KeyCode::Up);
        assert_eq!(input.text(), "pre new");
        press(&mut input, &mut recall, KeyCode::Up);
        assert_eq!(input.text(), "pre old");
        press(&mut input, &mut recall, KeyCode::Down);
        assert_eq!(input.text(), "pre new");
        press(&mut input, &mut recall, KeyCode::Down);
        assert_eq!(input.text(), "pre");
    }

    #[test]
    fn history3_recall_restores_trailing_newline() {
        let mut input = Input::new(EditMode::Emacs);
        let mut recall = Recall::new(vec!["history".into()]);
        input.insert("draft\n");
        press(&mut input, &mut recall, KeyCode::Up);
        press(&mut input, &mut recall, KeyCode::Up);
        assert_eq!(input.text(), "history");
        press(&mut input, &mut recall, KeyCode::Down);
        assert_eq!(input.text(), "draft\n");
    }

    #[test]
    fn history3_edit_ends_recall() {
        let mut input = Input::new(EditMode::Emacs);
        let mut recall = Recall::new(vec!["old".into()]);
        press(&mut input, &mut recall, KeyCode::Up);
        chars(&mut input, &mut recall, "!");
        press(&mut input, &mut recall, KeyCode::Down);
        assert_eq!(input.text(), "old!");
    }

    #[test]
    fn history3_vi_question_search_treats_query_as_literal() {
        let mut input = Input::new(EditMode::Vi);
        let mut recall = Recall::new(vec!["find x?".into()]);
        press(&mut input, &mut recall, KeyCode::Esc);
        chars(&mut input, &mut recall, "?");
        assert_eq!(input.mode(), PromptMode::ViInsert);
        chars(&mut input, &mut recall, "x?");
        assert_eq!(
            press(&mut input, &mut recall, KeyCode::Enter),
            KeyRoute::None
        );
        assert_eq!(input.text(), "find x?");
    }

    #[test]
    fn ctrl_c_closes_search_before_interrupting() {
        use ralph_core::chat_pane::{pane_action, Activity, PaneAction, PaneInput};

        for mode in [EditMode::Emacs, EditMode::Vi] {
            for (draft, expected) in [("draft", PaneAction::Clear), ("", PaneAction::Cancel)] {
                let mut input = Input::new(mode);
                let mut recall = Recall::new(vec!["needle".into()]);
                input.insert(draft);
                ctrl(&mut input, &mut recall, 'r');
                chars(&mut input, &mut recall, "needle");
                assert!(recall.preview().is_some());
                assert_eq!(ctrl(&mut input, &mut recall, 'c'), KeyRoute::None);
                assert!(recall.preview().is_none());
                assert_eq!(input.text(), draft);
                assert_eq!(ctrl(&mut input, &mut recall, 'c'), KeyRoute::Interrupt);
                assert_eq!(
                    pane_action(
                        PaneInput::Interrupt,
                        Activity::TurnRunning,
                        input.text().is_empty(),
                    ),
                    expected
                );
            }
        }
    }

    #[test]
    fn ctrl_t_opens_the_reader_and_escape_closes_it() {
        use ralph_core::chat_pair::QuestionKind;
        use ralph_core::chat_pane::{step, Event, Pane, Size};
        use std::time::Instant;

        let pane = Pane::new(Size {
            columns: 80,
            rows: 24,
        });
        let (pane, _) = step(pane, Event::Notice("kept".into()), Instant::now());
        let (mut pane, _) = step(pane, Event::Asked(QuestionKind::YesNo), Instant::now());
        assert!(reader::key(
            &mut pane,
            KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL)
        ));
        assert!(pane.kept.is_open());
        assert!(reader::key(
            &mut pane,
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)
        ));
        assert!(!pane.kept.is_open());
        assert_eq!(
            pane.hint.as_deref(),
            Some("answer pending: y/n (? shows the question)")
        );
    }

    #[test]
    fn a_typed_key_closes_the_reader_and_reaches_the_draft() {
        use ralph_core::chat_pane::{step, Event, Pane, Size};
        use std::time::Instant;

        let pane = Pane::new(Size {
            columns: 80,
            rows: 24,
        });
        let (mut pane, _) = step(pane, Event::Notice("kept".into()), Instant::now());
        let mut input = Input::new(EditMode::Emacs);
        let mut recall = Recall::new(vec![]);
        assert!(reader::key(
            &mut pane,
            KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL)
        ));
        let typed = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE);
        if !reader::key(&mut pane, typed) {
            input.key(typed, &mut recall);
        }
        assert!(!pane.kept.is_open());
        assert_eq!(input.text(), "x");
    }

    #[test]
    fn ctrl_t_closes_history_search_and_keeps_the_draft() {
        use ralph_core::chat_pane::{Pane, Size};

        let mut input = Input::new(EditMode::Emacs);
        let mut recall = Recall::new(vec!["old needle".into()]);
        let mut pane = Pane::new(Size {
            columns: 80,
            rows: 24,
        });
        chars(&mut input, &mut recall, "draft");
        ctrl(&mut input, &mut recall, 'r');
        chars(&mut input, &mut recall, "needle");
        assert!(recall.preview().is_some());
        assert!(read_key(
            &mut pane,
            &mut recall,
            KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
        ));
        assert!(pane.kept.is_open());
        assert!(recall.preview().is_none());
        assert_eq!(input.text(), "draft");
        assert!(read_key(
            &mut pane,
            &mut recall,
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        ));
        assert!(!pane.kept.is_open());
        assert!(recall.preview().is_none());
        assert_eq!(input.text(), "draft");
    }
}
