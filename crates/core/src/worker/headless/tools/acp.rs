use super::ToolSignal;
use crate::stream::{ToolCallId, ToolName};
use serde_json::Value;

pub fn acp_tool_signals(update: &Value, at: u64) -> Vec<ToolSignal> {
    signal(update, at).into_iter().collect()
}

fn signal(update: &Value, at: u64) -> Option<ToolSignal> {
    let kind = update["sessionUpdate"].as_str()?;
    if !matches!(kind, "tool_call" | "tool_call_update") {
        return None;
    }
    let id = ToolCallId::parse(update["toolCallId"].as_str()?)?;
    let status = update["status"].as_str();
    match status.or((kind == "tool_call").then_some("pending"))? {
        "pending" | "in_progress" => Some(ToolSignal::Started {
            id,
            name: ToolName::parse_wire(update["kind"].as_str().unwrap_or("tool")),
            at,
        }),
        "completed" | "failed" => Some(ToolSignal::Ended { id }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::ToolsInFlight;

    const FIXTURE: &str = include_str!("fixtures/agy.jsonl");

    fn signals(lines: usize) -> Vec<ToolSignal> {
        FIXTURE
            .lines()
            .take(lines)
            .enumerate()
            .flat_map(|(at, line)| {
                let frame: Value = serde_json::from_str(line).unwrap();
                acp_tool_signals(&frame["params"]["update"], at as u64)
            })
            .collect()
    }

    #[test]
    fn recorded_agy_turn_opens_and_closes_each_tool_call() {
        let id = |n| ToolCallId::parse(&format!("call_{n}\nfc_{n}")).unwrap();
        let started = |n, kind, at| ToolSignal::Started {
            id: id(n),
            name: ToolName::parse_wire(kind),
            at,
        };
        let ended = |n| ToolSignal::Ended { id: id(n) };
        assert_eq!(
            signals(usize::MAX),
            [
                started(1, "read", 1),
                ended(1),
                started(2, "execute", 3),
                started(3, "other", 4),
                ended(3),
                ended(2),
                ended(4),
                started(5, "search", 8),
                started(5, "tool", 9),
                ended(5),
            ]
        );
    }

    #[test]
    fn recorded_agy_turn_marks_the_running_command_by_kind() {
        let open = signals(5)
            .into_iter()
            .fold(ToolsInFlight::default(), ToolsInFlight::apply);
        let mark = open.mark().unwrap();
        assert_eq!(
            (mark.since, mark.others, mark.label()),
            (3, 1, "execute".into())
        );
        let pending = signals(10)
            .into_iter()
            .fold(ToolsInFlight::default(), ToolsInFlight::apply);
        assert_eq!(
            pending.mark().map(|mark| (mark.since, mark.label())),
            Some((8, "search".into()))
        );
        let closed = signals(usize::MAX)
            .into_iter()
            .fold(ToolsInFlight::default(), ToolsInFlight::apply);
        assert_eq!(closed.mark(), None);
    }

    #[test]
    fn a_tool_call_without_status_is_pending() {
        let update =
            serde_json::json!({"sessionUpdate": "tool_call", "toolCallId": "c", "kind": "search"});
        assert_eq!(
            acp_tool_signals(&update, 2),
            [ToolSignal::Started {
                id: ToolCallId::parse("c").unwrap(),
                name: ToolName::parse_wire("search"),
                at: 2,
            }]
        );
    }

    #[test]
    fn non_tool_updates_yield_nothing() {
        for update in [
            serde_json::json!({}),
            serde_json::json!({"sessionUpdate": "plan"}),
            serde_json::json!({"sessionUpdate": "tool_call", "status": "pending"}),
            serde_json::json!({"sessionUpdate": "tool_call_update", "toolCallId": "c"}),
        ] {
            assert_eq!(acp_tool_signals(&update, 1), []);
        }
    }
}
