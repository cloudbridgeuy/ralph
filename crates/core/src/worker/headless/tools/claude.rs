use super::ToolSignal;
use crate::stream::{ToolCallId, ToolName};
use serde_json::Value;

pub fn claude_tool_signals(line: &str, at: u64) -> Vec<ToolSignal> {
    let Ok(value) = serde_json::from_str::<Value>(line.trim()) else {
        return Vec::new();
    };
    let Some(content) = value["message"]["content"].as_array() else {
        return Vec::new();
    };
    let kind = value["type"].as_str();
    content
        .iter()
        .filter_map(|block| match (kind, block["type"].as_str()) {
            (Some("assistant"), Some("tool_use")) => Some(ToolSignal::Started {
                id: ToolCallId::parse(block["id"].as_str()?)?,
                name: ToolName::parse_wire(block["name"].as_str()?),
                at,
            }),
            (Some("user"), Some("tool_result")) => Some(ToolSignal::Ended {
                id: ToolCallId::parse(block["tool_use_id"].as_str()?)?,
            }),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::ToolsInFlight;

    const FIXTURE: &str = include_str!("fixtures/claude.jsonl");

    fn id(text: &str) -> ToolCallId {
        ToolCallId::parse(text).unwrap()
    }

    fn signals() -> Vec<ToolSignal> {
        FIXTURE
            .lines()
            .enumerate()
            .flat_map(|(at, line)| claude_tool_signals(line, at as u64))
            .collect()
    }

    #[test]
    fn recorded_claude_turn_opens_and_closes_each_tool() {
        let started = |text, name, at| ToolSignal::Started {
            id: id(text),
            name: ToolName::parse_wire(name),
            at,
        };
        let ended = |text| ToolSignal::Ended { id: id(text) };
        assert_eq!(
            signals(),
            [
                started("toolu_1", "ToolSearch", 1),
                ended("toolu_1"),
                started("toolu_2", "Bash", 4),
                started("toolu_3", "mcp__ralph-worker__set_status", 5),
                ended("toolu_3"),
                ended("toolu_2"),
            ]
        );
    }

    #[test]
    fn recorded_claude_turn_marks_the_oldest_open_tool() {
        let open = FIXTURE
            .lines()
            .take(6)
            .enumerate()
            .flat_map(|(at, line)| claude_tool_signals(line, at as u64))
            .fold(ToolsInFlight::default(), ToolsInFlight::apply);
        let mark = open.mark().unwrap();
        assert_eq!(
            (mark.since, mark.others, mark.label()),
            (4, 1, "Bash".into())
        );
        let closed = signals()
            .into_iter()
            .fold(ToolsInFlight::default(), ToolsInFlight::apply);
        assert_eq!(closed.mark(), None);
    }

    #[test]
    fn non_tool_lines_yield_nothing() {
        for line in ["", "not json", r#"{"type":"assistant","message":{}}"#] {
            assert_eq!(claude_tool_signals(line, 1), []);
        }
    }
}
