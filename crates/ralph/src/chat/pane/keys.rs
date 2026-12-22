#[cfg(test)]
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::pane::input::Input;
    use ralph_core::chat_edit_mode::{EditMode, PromptMode};
    use ralph_core::chat_pane::Recall;

    fn key(
        input: &mut Input,
        recall: &mut Recall,
        code: KeyCode,
        modifiers: KeyModifiers,
    ) -> KeyRoute {
        input.key(KeyEvent::new(code, modifiers), recall)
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
}
