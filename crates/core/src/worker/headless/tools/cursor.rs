use super::ToolSignal;
use crate::stream::{ToolCallId, ToolName};
use serde_json::Value;

pub fn cursor_tool_signals(line: &str, at: u64) -> Vec<ToolSignal> {
    serde_json::from_str::<Value>(line.trim())
        .ok()
        .and_then(|frame| signal(&frame, at))
        .into_iter()
        .collect()
}

fn signal(frame: &Value, at: u64) -> Option<ToolSignal> {
    if frame["type"] != "tool_call" {
        return None;
    }
    let id = ToolCallId::parse(frame["call_id"].as_str()?)?;
    match frame["subtype"].as_str()? {
        "started" => Some(ToolSignal::Started {
            id,
            name: ToolName::parse_wire(tool_kind(&frame["tool_call"]).unwrap_or("tool")),
            at,
        }),
        "completed" => Some(ToolSignal::Ended { id }),
        _ => None,
    }
}

fn tool_kind(call: &Value) -> Option<&str> {
    let key = call.as_object()?.keys().next()?;
    Some(key.strip_suffix("ToolCall").unwrap_or(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../../cursor_print/fixtures/tool.jsonl");

    fn id(text: &str) -> ToolCallId {
        ToolCallId::parse(text).unwrap()
    }

    #[test]
    fn hand_built_cursor_stream_opens_and_closes_the_read() {
        let signals: Vec<_> = FIXTURE
            .lines()
            .enumerate()
            .flat_map(|(at, line)| cursor_tool_signals(line, at as u64))
            .collect();
        assert_eq!(
            signals,
            [
                ToolSignal::Started {
                    id: id("call_1"),
                    name: ToolName::parse_wire("read"),
                    at: 1,
                },
                ToolSignal::Ended { id: id("call_1") },
            ]
        );
    }

    #[test]
    fn unnamed_cursor_tool_is_still_tracked() {
        let line = r#"{"type":"tool_call","subtype":"started","call_id":"c2","tool_call":{}}"#;
        assert_eq!(
            cursor_tool_signals(line, 9),
            [ToolSignal::Started {
                id: id("c2"),
                name: ToolName::parse_wire("tool"),
                at: 9,
            }]
        );
    }

    #[test]
    fn non_tool_lines_yield_nothing() {
        for line in [
            "",
            r#"{"type":"assistant"}"#,
            r#"{"type":"tool_call","subtype":"started"}"#,
        ] {
            assert_eq!(cursor_tool_signals(line, 1), []);
        }
    }
}
