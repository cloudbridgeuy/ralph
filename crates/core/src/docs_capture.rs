#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpliceError {
    MarkerMissing(String),
    MarkerTwice(String),
}

pub fn block<'a>(_page: &'a str, _name: &str) -> Option<&'a str> {
    None
}

pub fn splice(_page: &str, name: &str, _body: &str) -> Result<String, SpliceError> {
    Err(SpliceError::MarkerMissing(name.to_string()))
}

pub fn wire_ls_capture(_calls: &str) -> String {
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::read::parse_calls;
    use crate::wire::view::{ls_view, Pricing};
    use std::collections::BTreeMap;

    const WIRE_GUIDE: &str = include_str!("../../../docs/guide/ralph-wire.md");
    const SAMPLE_CALLS: &str = include_str!("../../../docs/examples/wire/calls.jsonl");

    const PAGE: &str = "intro\n<!-- capture: x -->\n```text\nold\n```\n<!-- /capture -->\noutro\n";
    const SPLICED: &str =
        "intro\n<!-- capture: x -->\n```text\nnew\nlines\n```\n<!-- /capture -->\noutro\n";

    #[test]
    fn block_returns_the_fenced_body_of_the_named_capture() {
        assert_eq!(block(PAGE, "x"), Some("old"));
    }

    #[test]
    fn splice_replaces_only_the_fenced_body_between_the_markers() {
        assert_eq!(splice(PAGE, "x", "new\nlines"), Ok(SPLICED.to_string()));
    }

    #[test]
    fn splice_twice_gives_the_same_page() {
        let once = splice(PAGE, "x", "new\nlines").unwrap_or_default();
        assert_eq!(splice(&once, "x", "new\nlines"), Ok(SPLICED.to_string()));
    }

    #[test]
    fn sample_calls_file_parses_without_a_partial_or_missing_row() {
        let calls = parse_calls("sample", Some(SAMPLE_CALLS.as_bytes()));
        let records = calls.map(|calls| calls.records).unwrap_or_default();
        let totals = ls_view(
            &records,
            false,
            &Pricing {
                provider: &crate::wire::provider::anthropic::Anthropic,
                overrides: &BTreeMap::new(),
            },
        )
        .totals;
        assert_eq!(
            (totals.counted >= 3, totals.partial, totals.missing),
            (true, 0, 0)
        );
    }

    #[test]
    fn wire_guide_ls_capture_matches_the_sample_calls() {
        assert_eq!(
            block(WIRE_GUIDE, "wire-ls"),
            Some(wire_ls_capture(SAMPLE_CALLS).as_str())
        );
    }
}
