use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ralph_core::threads_pane::BoardKey;

pub(super) fn map_key(key: KeyEvent) -> Option<BoardKey> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    if ctrl && matches!(key.code, KeyCode::Char('c' | 'd')) {
        return Some(BoardKey::Quit);
    }
    if ctrl || alt {
        return None;
    }
    match key.code {
        KeyCode::Char('q') => Some(BoardKey::Quit),
        KeyCode::Char('j') | KeyCode::Down => Some(BoardKey::Down),
        KeyCode::Char('k') | KeyCode::Up => Some(BoardKey::Up),
        KeyCode::Char(' ') => Some(BoardKey::ToggleWorkers),
        KeyCode::Right => Some(BoardKey::ExpandWorkers),
        KeyCode::Left => Some(BoardKey::FoldWorkers),
        // Enter is intentionally unbound (reserved for steering in GUZ-2189).
        KeyCode::Enter => None,
        _ => None,
    }
}
