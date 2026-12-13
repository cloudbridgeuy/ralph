use serde::{Deserialize, Serialize};

pub mod rail;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThinkingMode {
    Off,
    #[default]
    Preview,
    Full,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct ThoughtText(String);

impl ThoughtText {
    pub fn parse(raw: &str) -> Option<Self> {
        let text = crate::sanitize::strip_controls(raw).replace('\t', " ");
        (!text.is_empty()).then_some(Self(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ThoughtText {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value).ok_or("empty thinking text")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Thought {
    Chunk(ThoughtText),
    End,
}

#[cfg(test)]
mod tests {
    use super::ThoughtText;

    #[test]
    fn controls_cannot_round_trip_thinking() -> Result<(), Box<dyn std::error::Error>> {
        let text = ThoughtText::parse("a\u{1b}[31m\tb\r\u{7}\u{80}\nc");
        let encoded = serde_json::to_string(&text)?;
        let decoded: Option<ThoughtText> = serde_json::from_str(&encoded)?;
        assert_eq!(decoded, ThoughtText::parse("a[31m b\nc"));
        assert_eq!(ThoughtText::parse("\u{1b}\r\u{7}"), None);
        let decoded: ThoughtText = serde_json::from_str("\"a\\u001bb\"")?;
        assert_eq!(Some(decoded), ThoughtText::parse("ab"));
        Ok(())
    }
}
