use super::{acp_content_text, AcpToolOutput, ToolName, ToolPayload};
use serde_json::Value;

pub(super) fn identity(update: &Value) -> Option<ToolName> {
    let mcp = &update["_meta"]["fx"]["toolCall"]["mcp"];
    let server = mcp["server"].as_str().filter(|s| !s.is_empty())?;
    let tool = mcp["tool"].as_str().filter(|s| !s.is_empty())?;
    if update["sessionUpdate"].as_str() != Some("tool_call")
        || update["name"].as_str()? != format!("mcp_{server}_{tool}")
    {
        return None;
    }
    Some(ToolName::Mcp {
        server: server.to_owned(),
        tool: tool.to_owned(),
    })
}

pub(super) fn unwrap_payload(mut payload: ToolPayload) -> ToolPayload {
    if let (Some(expected), Some(AcpToolOutput::AcpContent(text))) =
        (&payload.fx_mcp, &payload.output)
    {
        if let Some(decoded) = unwrap_fx_mcp(expected, text) {
            payload.output = decoded.output;
            payload.is_error |= decoded.is_error;
        }
    }
    payload
}

fn unwrap_fx_mcp(expected: &ToolName, text: &str) -> Option<ToolPayload> {
    let ToolName::Mcp { server, tool } = expected else {
        return None;
    };
    let envelope: Value = serde_json::from_str(text).ok()?;
    if envelope["server"].as_str()? != server
        || envelope["tool"].as_str()? != format!("mcp_{server}_{tool}")
    {
        return None;
    }
    let result = envelope["result"].as_object()?;
    let is_error = match result.get("isError") {
        Some(value) => value.as_bool()?,
        None => false,
    };
    if let Some(content) = result.get("content") {
        let blocks = content.as_array()?;
        if blocks.iter().any(|block| {
            !block.is_object()
                || block.get("type").and_then(Value::as_str).is_none()
                || (block["type"].as_str() == Some("text") && !block["text"].is_string())
        }) {
            return None;
        }
    }
    let output = result
        .get("content")
        .and_then(acp_content_text)
        .or_else(|| {
            result
                .get("structuredContent")
                .filter(|v| !v.is_null())
                .map(Value::to_string)
        });
    Some(ToolPayload {
        output: Some(AcpToolOutput::AcpContent(
            output.unwrap_or_else(|| text.to_owned()),
        )),
        is_error,
        fx_mcp: None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::*;

    fn replay(stream: &mut AgyStream, call: Value, result: Value) -> ToolResult {
        stream.events(&AgyEvent::Update(&call));
        let events = stream.events(&AgyEvent::Update(&result));
        let [StreamEvent::User(user)] = events.as_slice() else {
            panic!("{events:?}")
        };
        user.message.content[0].clone()
    }

    fn call(id: &str, server: &str, tool: &str) -> Value {
        json!({"sessionUpdate":"tool_call","toolCallId":id,"name":format!("mcp_{server}_{tool}"),"_meta":{"fx":{"toolCall":{"mcp":{"server":server,"tool":tool}}}}})
    }

    fn result(id: &str, status: &str, text: &str) -> Value {
        json!({"sessionUpdate":"tool_call_update","toolCallId":id,"status":status,"content":[{"type":"content","content":{"type":"text","text":text}}]})
    }

    #[test]
    fn fx_mcp_replay_unwraps_echo_and_preserves_execute_structure() {
        let mut stream = AgyStream::default();
        let echo = r#"{"server":"ralph-chat","tool":"mcp_ralph-chat_probe_echo","result":{"content":[{"type":"text","text":"RALPH_PROBE_ECHO_7bd2a1"}],"isError":false}}"#;
        let got = replay(
            &mut stream,
            call("1", "ralph-chat", "probe_echo"),
            result("1", "completed", echo),
        );
        assert_eq!(got.output(), Some("RALPH_PROBE_ECHO_7bd2a1"));
        let execute = r#"{"server":"mcptools","tool":"mcp_mcptools_execute","result":{"content":[],"structuredContent":{"error":null,"logs":[],"result":4},"isError":false}}"#;
        let got = replay(
            &mut stream,
            call("2", "mcptools", "execute"),
            result("2", "completed", execute),
        );
        assert_eq!(got.output(), Some(r#"{"error":null,"logs":[],"result":4}"#));
    }
    #[test]
    fn discovery_and_call_tool_errors_merge_across_updates() {
        let mut stream = AgyStream::default();
        for tool in ["find_tools", "call_tool"] {
            let envelope = format!(
                r#"{{"server":"mcptools","tool":"mcp_mcptools_{tool}","result":{{"content":[{{"type":"text","text":"bad"}}],"isError":true}}}}"#
            );
            let got = replay(
                &mut stream,
                call(tool, "mcptools", tool),
                result(tool, "completed", &envelope),
            );
            assert_eq!(got.output(), Some("bad"));
            assert!(got.is_error());
        }
        let envelope = r#"{"server":"mcptools","tool":"mcp_mcptools_execute","result":{"content":[],"structuredContent":{"result":4},"isError":false}}"#;
        stream.events(&AgyEvent::Update(&call("x", "mcptools", "execute")));
        stream.events(&AgyEvent::Update(&json!({"sessionUpdate":"tool_call_update","toolCallId":"x","status":"in_progress","rawOutput":{"isError":true}})));
        let events = stream.events(&AgyEvent::Update(&result("x", "completed", envelope)));
        let [StreamEvent::User(user)] = events.as_slice() else {
            panic!("{events:?}")
        };
        assert!(user.message.content[0].is_error());
    }

    #[test]
    fn denied_malformed_unmatched_and_builtin_text_stays_visible() {
        let mut stream = AgyStream::default();
        for text in [
            r#"{"error":{"type":"tool_permission_denied"}}"#,
            "not json",
            r#"{"server":"other","tool":"mcp_mcptools_execute","result":{}}"#,
            r#"{"server":"mcptools","tool":"mcp_mcptools_other","result":{}}"#,
            r#"{"server":"mcptools","tool":"mcp_mcptools_execute","result":null}"#,
            r#"{"server":"mcptools","tool":"mcp_mcptools_execute","result":{}}"#,
            r#"{"server":"mcptools","tool":"mcp_mcptools_execute","result":{"content":"bad"}}"#,
            r#"{"server":"mcptools","tool":"mcp_mcptools_execute","result":{"content":[{"type":"text","text":"ok"}],"isError":"bad"}}"#,
        ] {
            let got = replay(
                &mut stream,
                call("x", "mcptools", "execute"),
                result("x", "failed", text),
            );
            assert_eq!(got.output(), Some(text));
            assert!(got.is_error());
        }
        let text = r#"{"server":"mcptools","tool":"mcp_mcptools_execute","result":{"content":[{"type":"text","text":"hidden"}]}}"#;
        let got = replay(
            &mut stream,
            json!({"sessionUpdate":"tool_call","toolCallId":"x","name":"Read"}),
            result("x", "completed", text),
        );
        assert_eq!(got.output(), Some(text));
        let mut mismatched = call("x", "mcptools", "execute");
        mismatched["name"] = json!("Read");
        let got = replay(&mut stream, mismatched, result("x", "completed", text));
        assert_eq!(got.output(), Some(text));
        let got = replay(
            &mut stream,
            call("x", "mcptools", "execute"),
            result("x", "completed", text),
        );
        assert_eq!(got.output(), Some("hidden"));
        let got = replay(
            &mut stream,
            json!({"sessionUpdate":"tool_call","toolCallId":"x","name":"Read"}),
            result("x", "completed", text),
        );
        assert_eq!(got.output(), Some(text));
        stream.events(&AgyEvent::Update(&call("x", "mcptools", "execute")));
        stream.events(&AgyEvent::Done {
            stop_reason: StopReason::EndTurn,
            usage: None,
        });
        let events = stream.events(&AgyEvent::Update(&result("x", "completed", text)));
        let [StreamEvent::User(user)] = events.as_slice() else {
            panic!("{events:?}")
        };
        assert_eq!(user.message.content[0].output(), Some(text));
    }
}
