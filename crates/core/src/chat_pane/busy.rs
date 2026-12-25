use crate::chat_thread::AutoMode;
use crate::chat_thread_auto::settle_busy;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusyText(String);

impl BusyText {
    pub fn merging(named: &str) -> Self {
        Self(settle_busy(named, AutoMode::Merge))
    }

    pub fn writing_tour() -> Self {
        Self("Writing tour\u{2026} Ctrl-C cancels".into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}
