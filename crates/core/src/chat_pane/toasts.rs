use std::collections::VecDeque;
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthChar;

pub const MAX_TOASTS: usize = 3;
pub const PASSING_LIFETIME: Duration = Duration::from_secs(10);
pub const LOG_CAP: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attention {
    Sticky,
    Passing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToastLine(String);

impl ToastLine {
    pub fn first_line(text: &str) -> Option<ToastLine> {
        text.lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(|line| ToastLine(line.to_string()))
    }

    pub fn fit(&self, columns: u16) -> &str {
        let mut used = 0usize;
        for (at, ch) in self.0.char_indices() {
            used += ch.width().unwrap_or(0);
            if used > usize::from(columns) {
                return &self.0[..at];
            }
        }
        &self.0
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub line: ToastLine,
    pub attention: Attention,
    pub shown_at: Instant,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Toasts(Vec<Toast>);

impl Toasts {
    pub fn as_slice(&self) -> &[Toast] {
        &self.0
    }

    pub fn push(&mut self, toast: Toast) {
        self.0.push(toast);
        if self.0.len() > MAX_TOASTS {
            self.0.remove(0);
        }
    }

    pub fn expire(&mut self, now: Instant) -> bool {
        let before = self.0.len();
        self.0.retain(|toast| {
            toast.attention == Attention::Sticky
                || now.saturating_duration_since(toast.shown_at) < PASSING_LIFETIME
        });
        self.0.len() != before
    }

    pub fn clear_sticky(&mut self) {
        self.0.retain(|toast| toast.attention == Attention::Passing);
    }

    pub fn dismiss_newest(&mut self) -> bool {
        match self
            .0
            .iter()
            .rposition(|toast| toast.attention == Attention::Passing)
        {
            Some(at) => {
                self.0.remove(at);
                true
            }
            None => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogEntry {
    Toast(ToastLine),
    Notice(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneLog<T>(VecDeque<T>);

impl<T> Default for PaneLog<T> {
    fn default() -> Self {
        Self(VecDeque::new())
    }
}

impl<T> PaneLog<T> {
    pub fn push(&mut self, entry: T) {
        if self.0.len() == LOG_CAP {
            self.0.pop_front();
        }
        self.0.push_back(entry);
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.0.iter()
    }
}
