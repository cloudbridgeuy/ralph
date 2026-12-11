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

pub const SPEC_HELP: &str = "\
Spec UI
Emit a fenced `spec` block containing flat JSON `{root, elements, state}` or RFC 6902 JSONL
patches (`add`, `replace`, `remove`).

Caps: 256 KiB input, 128 elements, depth 12, repeat 200, 512 resolved nodes.
Tones (closed set; never raw hex): `ok`, `bad`, `warn`, `info`, `accent`, `neutral`.
Expressions: `{\"$state\":\"/p\"}`, `{\"$item\":\"/p\"}`, `{\"$index\":true}`, `{\"$template\":\"${/p}\"}`.
Element fields: `type`, `props`, `children: []`, optional `visible` (`eq`/`neq`/`not`/`$and`/`$or`),
optional `repeat: {\"statePath\":\"/arr\"}`.

Components (strict props; unknown fields fail):
- `Card`: `{title, subtitle?, tone?}` (container)
- `Stack`: `{gap?}` (vertical container)
- `Row`: `{gap?, justify?: \"start\"|\"between\"|\"end\"}` (horizontal container)
- `KeyValue`: `{label, value, tone?}`
- `Pill`: `{label, tone?}`
- `Table`: `{columns: string[], rows: (string|{text, tone?})[][], alignRight?: number[], colWeights?: number[]}`
- `ProgressBar`: `{label, value, max?: 100, detail?, tone?}`
- `Spark`: `{label, values: number[], unit?, tone?}`
- `Callout`: `{title, body, tone?}`
- `Prose`: `{text, muted?}`

Example:
{\"op\":\"add\",\"path\":\"/root\",\"value\":\"c\"}
{\"op\":\"add\",\"path\":\"/state\",\"value\":{\"n\":\"3 / 4\"}}
{\"op\":\"add\",\"path\":\"/elements/c\",\"value\":{\"type\":\"Card\",\"props\":{\"title\":\"Status\",\"tone\":\"ok\"},\"children\":[\"r\"]}}
{\"op\":\"add\",\"path\":\"/elements/r\",\"value\":{\"type\":\"Row\",\"props\":{},\"children\":[\"k\",\"p\"]}}
{\"op\":\"add\",\"path\":\"/elements/k\",\"value\":{\"type\":\"KeyValue\",\"props\":{\"label\":\"Done\",\"value\":{\"$state\":\"/n\"},\"tone\":\"ok\"},\"children\":[]}}
{\"op\":\"add\",\"path\":\"/elements/p\",\"value\":{\"type\":\"Pill\",\"props\":{\"label\":\"CI green\",\"tone\":\"ok\"},\"children\":[]}}
";

pub fn parse_and_resolve(input: &str, limits: &SpecLimits) -> Result<ResolvedNode, SpecError> {
    let raw = patch::parse_raw(input, limits)?;
    eval::resolve_tree(&raw, limits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsonl_patches_parse_to_typed_resolved_ast() {
        let jsonl = concat!(
            "{\"op\":\"add\",\"path\":\"/root\",\"value\":\"card\"}\n",
            "{\"op\":\"add\",\"path\":\"/state\",\"value\":{\"sub\":\"draft\",\"items\":[\"a\",\"b\"]}}\n",
            "{\"op\":\"replace\",\"path\":\"/state/sub\",\"value\":\"live\"}\n",
            "{\"op\":\"add\",\"path\":\"/elements/card\",\"value\":{\"type\":\"Card\",\"props\":{\"title\":\"T\",\"subtitle\":{\"$state\":\"/sub\"},\"tone\":\"ok\"},\"children\":[\"pill\",\"hidden\"]}}\n",
            "{\"op\":\"add\",\"path\":\"/elements/pill\",\"value\":{\"type\":\"Pill\",\"props\":{\"label\":{\"$template\":\"item:${$item}#${$index}\"},\"tone\":\"info\"},\"repeat\":{\"statePath\":\"/items\"},\"children\":[]}}\n",
            "{\"op\":\"add\",\"path\":\"/elements/hidden\",\"value\":{\"type\":\"Prose\",\"props\":{\"text\":\"no\"},\"visible\":{\"eq\":[{\"$state\":\"/sub\"},\"off\"]},\"children\":[]}}\n",
            "{\"op\":\"add\",\"path\":\"/elements/tmp\",\"value\":{\"type\":\"Prose\",\"props\":{\"text\":\"x\"},\"children\":[]}}\n",
            "{\"op\":\"remove\",\"path\":\"/elements/tmp\"}\n",
        );
        let root = parse_and_resolve(jsonl, &SpecLimits::default()).unwrap();
        assert!(matches!(
            root.component,
            ResolvedComponent::Card(CardProps {
                ref title,
                subtitle: Some(ref sub),
                tone: Some(SpecTone::Ok),
            }) if title == "T" && sub == "live"
        ));
        assert_eq!(root.children.len(), 2);
        assert!(matches!(
            &root.children[0].component,
            ResolvedComponent::Pill(PillProps {
                label,
                tone: SpecTone::Info,
            }) if label == "item:a#0"
        ));
        assert!(matches!(
            &root.children[1].component,
            ResolvedComponent::Pill(PillProps {
                label,
                tone: SpecTone::Info,
            }) if label == "item:b#1"
        ));
    }

    #[test]
    fn unknown_component_and_hex_tone_fail_deserialization() {
        let bad_comp =
            r#"{"root":"x","elements":{"x":{"type":"Widget","props":{},"children":[]}}}"#;
        assert!(matches!(
            parse_and_resolve(bad_comp, &SpecLimits::default()),
            Err(SpecError::InvalidComponent(_))
        ));
        let hex_tone = r##"{"root":"x","elements":{"x":{"type":"Pill","props":{"label":"hi","tone":"#ff0000"},"children":[]}}}"##;
        assert!(matches!(
            parse_and_resolve(hex_tone, &SpecLimits::default()),
            Err(SpecError::InvalidComponent(_))
        ));
        let extra = r#"{"root":"x","elements":{"x":{"type":"Prose","props":{"text":"hi","color":"red"},"children":[]}}}"#;
        assert!(matches!(
            parse_and_resolve(extra, &SpecLimits::default()),
            Err(SpecError::InvalidComponent(_))
        ));
    }

    #[test]
    fn cycle_and_node_cap_reject_deterministically() {
        let cycle = r#"{"root":"a","elements":{"a":{"type":"Stack","props":{},"children":["b"]},"b":{"type":"Stack","props":{},"children":["a"]}}}"#;
        assert!(matches!(
            parse_and_resolve(cycle, &SpecLimits::default()),
            Err(SpecError::CycleDetected(_))
        ));
        let limits = SpecLimits {
            max_nodes: 2,
            ..SpecLimits::default()
        };
        let many = r#"{"root":"r","elements":{"r":{"type":"Stack","props":{},"children":["a","b"]},"a":{"type":"Prose","props":{"text":"1"},"children":[]},"b":{"type":"Prose","props":{"text":"2"},"children":[]}}}"#;
        assert!(matches!(
            parse_and_resolve(many, &limits),
            Err(SpecError::LimitExceeded("max_nodes"))
        ));
        let shallow = SpecLimits {
            max_depth: 0,
            ..SpecLimits::default()
        };
        assert!(matches!(
            parse_and_resolve(many, &shallow),
            Err(SpecError::LimitExceeded("max_depth"))
        ));
    }
}
