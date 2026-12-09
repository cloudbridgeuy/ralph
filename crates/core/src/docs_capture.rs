use std::collections::BTreeMap;

use crate::wire::provider::anthropic::Anthropic;
use crate::wire::read::{parse_calls, ReadError};
use crate::wire::view::{ls_table, ls_view, Pricing};

const CLOSE: &str = "\n```\n<!-- /capture -->";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpliceError {
    MarkerMissing(String),
    MarkerTwice(String),
}

fn open(name: &str) -> String {
    format!("<!-- capture: {name} -->\n```text\n")
}

fn span(page: &str, name: &str) -> Result<(usize, usize), SpliceError> {
    let open = open(name);
    let mut found = page.match_indices(&open).map(|(index, _)| index);
    let (Some(first), None) = (found.next(), found.next()) else {
        let error = match page.matches(&open).count() {
            0 => SpliceError::MarkerMissing(name.to_string()),
            _ => SpliceError::MarkerTwice(name.to_string()),
        };
        return Err(error);
    };
    let start = first + open.len();
    page[start..]
        .find(CLOSE)
        .map(|length| (start, start + length))
        .ok_or_else(|| SpliceError::MarkerMissing(name.to_string()))
}

pub fn block<'a>(page: &'a str, name: &str) -> Option<&'a str> {
    span(page, name).ok().map(|(start, end)| &page[start..end])
}

pub fn splice(page: &str, name: &str, body: &str) -> Result<String, SpliceError> {
    let (start, end) = span(page, name)?;
    Ok(format!("{}{body}{}", &page[..start], &page[end..]))
}

pub fn wire_ls_capture(calls: &str) -> Result<String, ReadError> {
    let records = parse_calls("sample calls", Some(calls.as_bytes()))?.records;
    let pricing = Pricing {
        provider: &Anthropic,
        overrides: &BTreeMap::new(),
    };
    Ok(ls_table(&ls_view(&records, false, &pricing)))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn splice_leaves_a_page_without_the_capture_markers_an_error() {
        assert_eq!(
            splice("no markers\n", "x", "new"),
            Err(SpliceError::MarkerMissing("x".to_string()))
        );
    }

    #[test]
    fn splice_refuses_a_capture_named_twice() {
        let twice = format!("{PAGE}{PAGE}");
        assert_eq!(
            splice(&twice, "x", "new"),
            Err(SpliceError::MarkerTwice("x".to_string()))
        );
    }

    #[test]
    fn block_returns_none_when_the_name_is_not_in_the_page() {
        assert_eq!(block(PAGE, "y"), None);
    }

    #[test]
    fn sample_calls_file_parses_without_a_partial_or_missing_row() {
        let calls = parse_calls("sample", Some(SAMPLE_CALLS.as_bytes()));
        let records = calls.map(|calls| calls.records).unwrap_or_default();
        let totals = ls_view(
            &records,
            false,
            &Pricing {
                provider: &Anthropic,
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
            Some(wire_ls_capture(SAMPLE_CALLS).unwrap_or_default().as_str())
        );
    }
}
