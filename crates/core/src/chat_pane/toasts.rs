use std::collections::VecDeque;
use std::time::Duration;

pub const PASSING_LIFETIME: Duration = Duration::from_secs(10);
pub const LOG_CAP: usize = 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToastLine(String);

impl ToastLine {
    pub fn first_line(text: &str) -> Option<ToastLine> {
        text.lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(|line| ToastLine(line.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogEntry {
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
