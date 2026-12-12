use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct CatalogToolName(String);

impl CatalogToolName {
    pub fn parse(raw: &str) -> Option<Self> {
        (!raw.is_empty()
            && raw == raw.trim()
            && !raw.chars().any(char::is_control)
            && raw.chars().count() <= 100)
            .then(|| Self(raw.to_owned()))
    }
}

impl<'de> Deserialize<'de> for CatalogToolName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::parse(&String::deserialize(deserializer)?)
            .ok_or_else(|| serde::de::Error::custom("invalid catalog tool name"))
    }
}

impl fmt::Display for CatalogToolName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallToolPermissions {
    pub allow_writes: bool,
    pub allow_spend: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallToolInvocation {
    pub target: CatalogToolName,
    pub permissions: CallToolPermissions,
    pub summary: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallToolResult {
    pub target: CatalogToolName,
    pub content: Option<String>,
    pub truncated: bool,
}
