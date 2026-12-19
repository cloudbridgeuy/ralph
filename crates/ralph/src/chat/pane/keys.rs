use crossterm::event::{KeyCode, KeyEvent};
use ralph_core::chat_pane::PaneKey;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyRoute {
    Pane(PaneKey),
    Textarea,
}

pub(super) fn route(key: KeyEvent, draft_is_empty: bool) -> KeyRoute {
    match key.code {
        KeyCode::Esc if draft_is_empty => KeyRoute::Pane(PaneKey::DismissToast),
        _ => KeyRoute::Textarea,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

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
    fn escape_on_a_draft_with_text_goes_to_the_textarea() {
        assert_eq!(route(press(KeyCode::Esc), false), KeyRoute::Textarea);
    }

    #[test]
    fn a_letter_goes_to_the_textarea_even_on_an_empty_draft() {
        assert_eq!(route(press(KeyCode::Char('a')), true), KeyRoute::Textarea);
    }
}
