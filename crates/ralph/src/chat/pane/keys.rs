use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ralph_core::chat_pane::PaneKey;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyRoute {
    Pane(PaneKey),
    OpenEditor,
    PasteImage,
    HistoryUp,
    HistoryDown,
    Complete,
    ClearDraft,
    Newline,
    Textarea,
}

pub(super) fn route(key: KeyEvent, draft_is_empty: bool, esc_twice: bool) -> KeyRoute {
    match key.code {
        KeyCode::Esc if esc_twice && !draft_is_empty => KeyRoute::ClearDraft,
        KeyCode::Esc if draft_is_empty => KeyRoute::Pane(PaneKey::DismissToast),
        KeyCode::Char('g') if key.modifiers.contains(KeyModifiers::CONTROL) => KeyRoute::OpenEditor,
        KeyCode::Char('v') if key.modifiers.contains(KeyModifiers::CONTROL) => KeyRoute::PasteImage,
        KeyCode::Char('j') if key.modifiers.contains(KeyModifiers::CONTROL) => KeyRoute::Newline,
        KeyCode::Tab => KeyRoute::Complete,
        KeyCode::Up if key.modifiers.is_empty() => KeyRoute::HistoryUp,
        KeyCode::Down if key.modifiers.is_empty() => KeyRoute::HistoryDown,
        _ => KeyRoute::Textarea,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::pane::draw::lines_area;
    use ratatui_textarea::{CursorMove, TextArea};

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn escape_on_an_empty_draft_maps_to_dismiss_toast() {
        assert_eq!(
            route(press(KeyCode::Esc), true, false),
            KeyRoute::Pane(PaneKey::DismissToast)
        );
    }

    #[test]
    fn ctrl_g_opens_the_editor_whatever_the_draft_holds() {
        let key = KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL);
        assert_eq!(route(key, false, false), KeyRoute::OpenEditor);
    }

    #[test]
    fn ctrl_v_asks_for_an_image_paste() {
        let key = KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL);
        assert_eq!(route(key, true, false), KeyRoute::PasteImage);
    }

    #[test]
    fn up_and_down_ask_for_history() {
        assert_eq!(route(press(KeyCode::Up), false, false), KeyRoute::HistoryUp);
        assert_eq!(
            route(press(KeyCode::Down), false, false),
            KeyRoute::HistoryDown
        );
    }

    #[test]
    fn tab_asks_for_completion_not_spaces() {
        assert_eq!(route(press(KeyCode::Tab), false, false), KeyRoute::Complete);
        assert_eq!(route(press(KeyCode::Tab), true, false), KeyRoute::Complete);
    }

    #[test]
    fn escape_on_a_draft_with_text_goes_to_the_textarea() {
        assert_eq!(route(press(KeyCode::Esc), false, false), KeyRoute::Textarea);
    }

    #[test]
    fn a_second_escape_clears_a_draft_with_text_and_dismisses_on_an_empty_one() {
        assert_eq!(
            route(press(KeyCode::Esc), false, true),
            KeyRoute::ClearDraft
        );
        assert_eq!(
            route(press(KeyCode::Esc), true, true),
            KeyRoute::Pane(PaneKey::DismissToast)
        );
    }

    fn typed(area: &mut TextArea<'static>, key: KeyEvent) {
        match route(key, area.is_empty(), false) {
            KeyRoute::Newline => area.insert_newline(),
            KeyRoute::Textarea => {
                area.input(key);
            }
            other => panic!("{other:?} is not an edit"),
        }
    }

    #[test]
    fn ctrl_j_inserts_a_newline_on_a_draft_and_on_an_empty_one() {
        let ctrl_j = KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL);
        let mut area = lines_area(vec!["ab".into()]);
        area.move_cursor(CursorMove::End);
        typed(&mut area, ctrl_j);
        typed(&mut area, press(KeyCode::Char('c')));
        assert_eq!(area.lines(), ["ab", "c"]);
        let mut empty = lines_area(Vec::new());
        typed(&mut empty, ctrl_j);
        assert_eq!(empty.lines(), ["", ""]);
    }

    #[test]
    fn a_letter_goes_to_the_textarea_even_on_an_empty_draft() {
        assert_eq!(
            route(press(KeyCode::Char('a')), true, false),
            KeyRoute::Textarea
        );
    }
}
