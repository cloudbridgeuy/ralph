use serde::{Deserialize, Serialize};
use std::fmt;

pub const MAX_ID_CHARS: usize = 32;
pub(crate) const MAIN: &str = "main";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ThreadId(String);

impl ThreadId {
    pub fn parse(s: &str) -> Result<ThreadId, String> {
        let valid = (1..=MAX_ID_CHARS).contains(&s.len())
            && !s.starts_with('-')
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !valid {
            return Err(format!(
                "'{s}' is not a thread name. Use 1 to {MAX_ID_CHARS} lowercase letters, digits or dashes, not starting with a dash."
            ));
        }
        if s == MAIN {
            return Err("'main' is the main chat, not a thread name.".to_string());
        }
        Ok(ThreadId(s.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ThreadId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for ThreadId {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        ThreadId::parse(&value)
    }
}

impl From<ThreadId> for String {
    fn from(id: ThreadId) -> Self {
        id.0
    }
}
