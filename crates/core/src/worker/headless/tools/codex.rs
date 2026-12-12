use super::ToolSignal;
use crate::stream::{ToolCallId, ToolName};
use serde_json::Value;

const TOOL_ITEMS: [&str; 6] = [
    "commandExecution",
    "mcpToolCall",
    "collabAgentToolCall",
    "fileChange",
    "webSearch",
    "imageView",
];

pub fn codex_tool_signals(line: &str, at: u64) -> Vec<ToolSignal> {
    serde_json::from_str::<Value>(line.trim())
        .ok()
        .and_then(|frame| signal(&frame, at))
        .into_iter()
        .collect()
}

fn signal(frame: &Value, at: u64) -> Option<ToolSignal> {
    let item = &frame["params"]["item"];
    let kind = item["type"]
        .as_str()
        .filter(|kind| TOOL_ITEMS.contains(kind))?;
    let id = ToolCallId::parse(item["id"].as_str()?)?;
    match frame["method"].as_str()? {
        "item/started" => Some(ToolSignal::Started {
            id,
            name: tool_name(kind, item),
            at,
        }),
        "item/completed" => Some(ToolSignal::Ended { id }),
        _ => None,
    }
}

fn tool_name(kind: &str, item: &Value) -> ToolName {
    match (kind, item["server"].as_str(), item["tool"].as_str()) {
        ("mcpToolCall", Some(server), Some(tool)) => {
            ToolName::parse_wire(&format!("mcp__{server}__{tool}"))
        }
        _ => ToolName::parse_wire(kind),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::ToolsInFlight;

    const FIXTURE: &str = include_str!("fixtures/codex.jsonl");

    fn signals(lines: usize) -> Vec<ToolSignal> {
        FIXTURE
            .lines()
            .take(lines)
            .enumerate()
            .flat_map(|(at, line)| codex_tool_signals(line, at as u64))
            .collect()
    }

    #[test]
    fn recorded_codex_turn_opens_and_closes_each_tool_item() {
        let id = |text| ToolCallId::parse(text).unwrap();
        let started = |text, name, at| ToolSignal::Started {
            id: id(text),
            name: ToolName::parse_wire(name),
            at,
        };
        let ended = |text| ToolSignal::Ended { id: id(text) };
        assert_eq!(
            signals(usize::MAX),
            [
                started("exec-1", "commandExecution", 3),
                started("mcp-1", "mcp__ralph-worker__set_status", 4),
                ended("mcp-1"),
                ended("exec-1"),
                started("patch-1", "fileChange", 8),
                ended("patch-1"),
            ]
        );
    }

    #[test]
    fn recorded_codex_turn_marks_the_running_command() {
        let open = signals(7)
            .into_iter()
            .fold(ToolsInFlight::default(), ToolsInFlight::apply);
        let mark = open.mark().unwrap();
        assert_eq!(
            (mark.since, mark.others, mark.label()),
            (3, 0, "commandExecution".into())
        );
        let closed = signals(usize::MAX)
            .into_iter()
            .fold(ToolsInFlight::default(), ToolsInFlight::apply);
        assert_eq!(closed.mark(), None);
    }

    #[test]
    fn non_tool_items_and_garbage_yield_nothing() {
        for line in [
            "",
            "not json",
            r#"{"method":"item/started","params":{"item":{"type":"agentMessage","id":"m"}}}"#,
            r#"{"method":"item/started","params":{"item":{"type":"commandExecution"}}}"#,
        ] {
            assert_eq!(codex_tool_signals(line, 1), []);
        }
    }
}
