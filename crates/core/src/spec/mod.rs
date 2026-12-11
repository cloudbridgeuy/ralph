mod ast;
mod eval;
mod patch;

use std::fmt;

pub use ast::{
    CalloutProps, CardProps, Justify, KeyValueProps, PillProps, ProgressBarProps, ProseProps,
    ResolvedComponent, ResolvedNode, RowProps, SparkProps, SpecTone, StackProps, TableCell,
    TableProps, TonedCell,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpecLimits {
    pub max_bytes: usize,
    pub max_elements: usize,
    pub max_depth: usize,
    pub max_repeat: usize,
    pub max_nodes: usize,
}

impl Default for SpecLimits {
    fn default() -> Self {
        Self {
            max_bytes: 256 * 1024,
            max_elements: 128,
            max_depth: 12,
            max_repeat: 200,
            max_nodes: 512,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpecError {
    InputTooLarge,
    InvalidJson(String),
    InvalidPatch(String),
    MissingElement(String),
    CycleDetected(String),
    LimitExceeded(&'static str),
    InvalidComponent(String),
}

impl fmt::Display for SpecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputTooLarge => write!(f, "spec exceeds max_bytes"),
            Self::InvalidJson(msg) => write!(f, "invalid spec JSON: {msg}"),
            Self::InvalidPatch(msg) => write!(f, "invalid JSON patch: {msg}"),
            Self::MissingElement(id) => write!(f, "missing element: {id}"),
            Self::CycleDetected(id) => write!(f, "cycle detected at element: {id}"),
            Self::LimitExceeded(limit) => write!(f, "spec limit exceeded: {limit}"),
            Self::InvalidComponent(msg) => write!(f, "invalid component: {msg}"),
        }
    }
}

impl std::error::Error for SpecError {}

pub fn parse_and_resolve(input: &str, limits: &SpecLimits) -> Result<ResolvedNode, SpecError> {
    let raw = patch::parse_raw(input, limits)?;
    eval::resolve_tree(&raw, limits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_catalog_rejects_unknown_component_and_hex_tone() {
        let bad = r#"{"type":"Widget","props":{}}"#;
        assert!(serde_json::from_str::<ResolvedComponent>(bad).is_err());
        let hex = r##"{"type":"Pill","props":{"label":"hi","tone":"#ff0000"}}"##;
        assert!(serde_json::from_str::<ResolvedComponent>(hex).is_err());
        let ok = r#"{"type":"Pill","props":{"label":"ok","tone":"ok"}}"#;
        let parsed: ResolvedComponent = serde_json::from_str(ok).unwrap();
        assert!(matches!(
            parsed,
            ResolvedComponent::Pill(PillProps {
                tone: SpecTone::Ok,
                ..
            })
        ));
    }
}
