use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RetiredKey {
    AskSection,
    AskPathColor,
}

impl RetiredKey {
    pub fn parse(key: &str) -> Option<Self> {
        match key.split('.').next() {
            Some("ask") => Some(Self::AskSection),
            _ if key == "ask_path" => Some(Self::AskPathColor),
            _ => None,
        }
    }
}

impl fmt::Display for RetiredKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AskSection => "[ask] is no longer used; remove it",
            Self::AskPathColor => "[theme.ui] ask_path is no longer used; remove it",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retired_key_parses_whole_segments_only() {
        let parsed = [
            "ask",
            "ask.permissions",
            "ask.claude.permission_mode",
            "ask_path",
            "asks",
            "ask_paths",
            "task",
            "ask_path.x",
            "chat.ask",
        ]
        .map(RetiredKey::parse);
        use RetiredKey::{AskPathColor, AskSection};
        assert_eq!(
            parsed,
            [
                Some(AskSection),
                Some(AskSection),
                Some(AskSection),
                Some(AskPathColor),
                None,
                None,
                None,
                None,
                None,
            ]
        );
    }
}
