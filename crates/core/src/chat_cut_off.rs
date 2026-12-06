use crate::chat_memory::{Entry, Role, Trigger};

pub const NOTE: &str =
    "Turn cut off. Reply lost. Tools may have run: check before you repeat them.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CutTurn {
    pub trigger: Trigger,
    pub lines: Vec<String>,
    pub log_len: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Leftover {
    None,
    MarkerOnly,
    Known(CutTurn),
}

pub fn cut_off_rows(_left: &Leftover, _log: &[Entry]) -> Vec<(Role, String)> {
    Vec::new()
}

#[cfg(test)]
mod tests;
