use crate::chat::keys::drain_input;
use crossterm::event::{poll, read, Event, KeyCode, KeyEventKind, KeyModifiers};
use ralph_server::warn::warn_if_err;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

#[derive(Clone)]
pub(super) struct EarlyKeys {
    armed: Arc<AtomicBool>,
    typed: Arc<Mutex<String>>,
    break_flag: Arc<AtomicBool>,
}

fn push_key(typed: &mut String, event: Event) {
    let key = match event {
        Event::Paste(text) => return typed.push_str(&text),
        Event::Key(key) if key.kind != KeyEventKind::Release => key,
        _ => return,
    };
    let is_plain = (key.modifiers - KeyModifiers::SHIFT).is_empty();
    match key.code {
        KeyCode::Enter => typed.push('\n'),
        KeyCode::Char('j') if key.modifiers == KeyModifiers::CONTROL => typed.push('\n'),
        KeyCode::Char(c) if is_plain => typed.push(c),
        KeyCode::Tab => typed.push('\t'),
        KeyCode::Backspace => drop(typed.pop()),
        _ => {}
    }
}

fn push_waiting_keys(typed: &mut String) -> io::Result<()> {
    while poll(Duration::ZERO)? {
        push_key(typed, read()?);
    }
    Ok(())
}

impl EarlyKeys {
    pub(super) fn new(break_flag: &Arc<AtomicBool>) -> Self {
        Self {
            armed: Arc::default(),
            typed: Arc::default(),
            break_flag: Arc::clone(break_flag),
        }
    }

    fn typed(&self) -> MutexGuard<'_, String> {
        self.typed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn arm(&self, is_prefilled: bool) {
        self.armed.store(is_prefilled, Ordering::SeqCst);
    }

    pub(super) fn collect_once_painted(&self) {
        if !self.armed.swap(false, Ordering::SeqCst) {
            return;
        }
        let mut typed = self.typed();
        warn_if_err(push_waiting_keys(&mut typed), "Failed to read early keys");
        typed.push_str(&drain_input());
        if !typed.trim().is_empty() {
            self.break_flag.store(true, Ordering::SeqCst);
        }
    }

    pub(super) fn take(&self) -> Option<String> {
        let typed = std::mem::take(&mut *self.typed());
        let text = typed.trim_matches('\n');
        (!text.trim().is_empty()).then(|| text.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;

    #[test]
    fn keys_become_text_and_a_control_key_does_not() {
        let key = |code, modifiers| Event::Key(KeyEvent::new(code, modifiers));
        let mut typed = String::new();
        for event in [
            key(KeyCode::Char('A'), KeyModifiers::SHIFT),
            key(KeyCode::Char('x'), KeyModifiers::NONE),
            key(KeyCode::Backspace, KeyModifiers::NONE),
            key(KeyCode::Char('c'), KeyModifiers::CONTROL),
            key(KeyCode::Char('j'), KeyModifiers::CONTROL),
            Event::Paste("b c".to_string()),
            key(KeyCode::Enter, KeyModifiers::NONE),
        ] {
            push_key(&mut typed, event);
        }
        assert_eq!(typed, "A\nb c\n");
    }
}
