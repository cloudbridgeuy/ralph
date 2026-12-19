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
    Textarea,
}

pub(super) fn route(key: KeyEvent, draft_is_empty: bool) -> KeyRoute {
    match key.code {
        KeyCode::Esc if draft_is_empty => KeyRoute::Pane(PaneKey::DismissToast),
        KeyCode::Char('g') if key.modifiers.contains(KeyModifiers::CONTROL) => KeyRoute::OpenEditor,
        KeyCode::Char('v') if key.modifiers.contains(KeyModifiers::CONTROL) => KeyRoute::PasteImage,
        KeyCode::Tab => KeyRoute::Complete,
        KeyCode::Up => KeyRoute::HistoryUp,
        KeyCode::Down => KeyRoute::HistoryDown,
        _ => KeyRoute::Textarea,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn escape_on_an_empty_draft_maps_to_dismiss_toast() {
        assert_eq!(
            route(press(KeyCode::Esc), true),
            KeyRoute::Pane(PaneKey::DismissToast)
        );
    }

    #[test]
    fn ctrl_g_opens_the_editor_whatever_the_draft_holds() {
        let key = KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL);
        assert_eq!(route(key, false), KeyRoute::OpenEditor);
    }

    #[test]
    fn ctrl_v_asks_for_an_image_paste() {
        let key = KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL);
        assert_eq!(route(key, true), KeyRoute::PasteImage);
    }

    #[test]
    fn up_and_down_ask_for_history() {
        assert_eq!(route(press(KeyCode::Up), false), KeyRoute::HistoryUp);
        assert_eq!(route(press(KeyCode::Down), false), KeyRoute::HistoryDown);
    }

    #[test]
    fn tab_asks_for_completion_not_spaces() {
        assert_eq!(route(press(KeyCode::Tab), false), KeyRoute::Complete);
        assert_eq!(route(press(KeyCode::Tab), true), KeyRoute::Complete);
    }

    #[test]
    fn escape_on_a_draft_with_text_goes_to_the_textarea() {
        assert_eq!(route(press(KeyCode::Esc), false), KeyRoute::Textarea);
    }

    #[test]
    fn a_letter_goes_to_the_textarea_even_on_an_empty_draft() {
        assert_eq!(route(press(KeyCode::Char('a')), true), KeyRoute::Textarea);
    }
}
