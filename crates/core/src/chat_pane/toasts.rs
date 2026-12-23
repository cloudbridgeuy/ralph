use std::time::Duration;

pub const PASSING_LIFETIME: Duration = Duration::from_secs(10);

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
