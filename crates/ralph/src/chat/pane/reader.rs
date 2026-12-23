use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ralph_core::chat_pane::Pane;

pub(in crate::chat::pane) fn key(pane: &mut Pane, key: KeyEvent) -> bool {
    if key.code == KeyCode::Char('t') && key.modifiers.contains(KeyModifiers::CONTROL) {
        pane.kept.open(None);
        return true;
    }
    if !pane.kept.is_open() {
        return false;
    }
    let height = pane
        .size
        .rows
        .saturating_sub(2 + super::super::draw::held_rows(pane).len() as u16);
    let delta = match key.code {
        KeyCode::Up => -1,
        KeyCode::Down => 1,
        KeyCode::PageUp => -(height as isize),
        KeyCode::PageDown => height as isize,
        KeyCode::Esc => {
            pane.kept.close();
            return true;
        }
        _ => {
            pane.kept.close();
            return false;
        }
    };
    pane.kept.scroll(delta, pane.size.columns, height);
    true
}
