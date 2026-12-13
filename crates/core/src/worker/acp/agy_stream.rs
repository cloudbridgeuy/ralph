use crate::chat_thinking::{Thought, ThoughtText};
pub use crate::stream::StopReason;
use crate::stream::{
    AssistantEvent, AssistantMessage, ContentBlock, ModelName, OutputTokensDetails, ResultEvent,
    ResultSubtype, StreamEvent, SystemEvent, SystemSubtype, TerminalReason, ToolCallId, ToolName,
    ToolOutcome, ToolOutput, ToolResult, Usage, UserEvent, UserMessage,
};
use crate::worker::{agy_turn_usage, AgyUsage};
use serde_json::{json, Value};
use std::collections::HashMap;

mod fx_mcp;
#[cfg(test)]
mod thinking_tests;

pub enum AgyEvent<'a> {
    Update(&'a Value),
    Done {
        stop_reason: StopReason,
        usage: Option<&'a AgyUsage>,
    },
}

pub fn agy_stream_events(event: &AgyEvent) -> Vec<StreamEvent> {
    match event {
        AgyEvent::Update(update) => update_events(update),
        AgyEvent::Done { stop_reason, usage } => vec![StreamEvent::Result(ResultEvent {
            subtype: Some(ResultSubtype::Success),
            total_cost_usd: None,
            cost_usd: None,
            duration_ms: None,
            duration_api_ms: None,
            usage: usage.and_then(claude_usage),
            session_id: None,
            num_turns: None,
            result: None,
            terminal_reason: Some(TerminalReason::from(stop_reason)),
            model_usage: Default::default(),
        })],
    }
}

#[derive(Default)]
pub struct AgyStream {
    held: String,
    init: Option<ModelName>,
    pending_tools: HashMap<ToolCallId, ToolPayload>,
    thinking: bool,
}

pub fn acp_init_event(model: &str) -> StreamEvent {
    StreamEvent::System(SystemEvent {
        subtype: Some(SystemSubtype::Init),
        session_id: None,
        model: ModelName::parse(model),
    })
}

impl AgyStream {
    pub fn for_model(model: &str) -> Self {
        Self {
            held: String::new(),
            init: ModelName::parse(model),
            pending_tools: HashMap::new(),
            thinking: false,
        }
    }

    pub fn events(&mut self, event: &AgyEvent) -> Vec<StreamEvent> {
        let mut events: Vec<StreamEvent> = self
            .init
            .take()
            .map(|model| acp_init_event(model.as_str()))
            .into_iter()
            .collect();
        events.extend(self.turn_events(event));
        events
    }

    pub fn chat_update(&mut self, update: &Value) -> (Vec<StreamEvent>, Option<Thought>) {
        let kind = update["sessionUpdate"].as_str();
        if kind == Some("agent_thought_chunk") {
            let text = (update["content"]["type"].as_str() == Some("text"))
                .then(|| {
                    update["content"]["text"]
                        .as_str()
                        .and_then(ThoughtText::parse)
                })
                .flatten();
            let mut events: Vec<_> = self
                .init
                .take()
                .map(|model| acp_init_event(model.as_str()))
                .into_iter()
                .collect();
            if text.is_some() {
                events.extend(self.release());
                self.thinking = true;
            }
            return (events, text.map(Thought::Chunk));
        }
        let end = matches!(
            kind,
            Some("agent_message_chunk" | "tool_call" | "tool_call_update")
        ) && std::mem::take(&mut self.thinking);
        (
            self.events(&AgyEvent::Update(update)),
            end.then_some(Thought::End),
        )
    }

    pub fn finish(&mut self, stop_reason: StopReason, usage: Option<Usage>) -> Vec<StreamEvent> {
        let mut events = self.events(&AgyEvent::Done {
            stop_reason,
            usage: None,
        });
        if let Some(StreamEvent::Result(result)) = events.last_mut() {
            result.usage = usage;
        }
        events
    }

    fn turn_events(&mut self, event: &AgyEvent) -> Vec<StreamEvent> {
        if let AgyEvent::Update(update) = event {
            if update["sessionUpdate"].as_str() == Some("agent_message_chunk") {
                return self.hold(update["content"]["text"].as_str().unwrap_or_default());
            }
        }
        let breaks_text = match event {
            AgyEvent::Update(update) => matches!(
                update["sessionUpdate"].as_str(),
                Some("tool_call" | "tool_call_update")
            ),
            AgyEvent::Done { .. } => true,
        };
        let mut events = if breaks_text {
            self.release()
        } else {
            Vec::new()
        };
        match event {
            AgyEvent::Update(update) => {
                if let Some(parsed) = ParsedToolUpdate::parse(update) {
                    match parsed.phase {
                        ToolUpdatePhase::InProgress => {
                            self.record_pending(parsed.id, parsed.payload);
                        }
                        ToolUpdatePhase::Terminal(_) => {
                            let prior = parsed
                                .id
                                .as_ref()
                                .and_then(|id| self.pending_tools.remove(id));
                            if let Some(result) = parsed.into_result(prior) {
                                events.push(tool_result_event(result));
                            }
                        }
                    }
                    return events;
                }
                if update["sessionUpdate"].as_str() == Some("tool_call") {
                    self.record_pending(parse_tool_call_id(update), ToolPayload::parse(update));
                }
                events.extend(agy_stream_events(event));
            }
            AgyEvent::Done { .. } => {
                self.pending_tools.clear();
                events.extend(agy_stream_events(event));
            }
        }
        events
    }

    fn record_pending(&mut self, id: Option<ToolCallId>, payload: ToolPayload) {
        let Some(id) = id else {
            return;
        };
        if payload.is_empty() {
            return;
        }
        let merged = match self.pending_tools.remove(&id) {
            Some(prior) => prior.merge(payload),
            None => payload,
        };
        self.pending_tools.insert(id, merged);
    }

    fn hold(&mut self, text: &str) -> Vec<StreamEvent> {
        self.held.push_str(text);
        let end = safe_end(&self.held);
        if end == 0 {
            return Vec::new();
        }
        let ready: String = self.held.drain(..end).collect();
        vec![assistant(ContentBlock::Text { text: ready })]
    }

    fn release(&mut self) -> Vec<StreamEvent> {
        if self.held.is_empty() {
            return Vec::new();
        }
        vec![assistant(ContentBlock::Text {
            text: std::mem::take(&mut self.held),
        })]
    }
}

fn safe_end(held: &str) -> usize {
    let mut fenced = false;
    let mut offset = 0;
    let mut safe = 0;
    for line in held.split_inclusive('\n') {
        if !line.ends_with('\n') {
            break;
        }
        offset += line.len();
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            fenced = !fenced;
        }
        if !fenced && !trimmed.starts_with('|') {
            safe = offset;
        }
    }
    safe
}

fn parse_tool_call_id(update: &Value) -> Option<ToolCallId> {
    update["toolCallId"].as_str().and_then(ToolCallId::parse)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AcpToolStatus {
    Completed,
    Failed,
}

fn to_stream_outcome(status: AcpToolStatus, raw_is_error: bool) -> ToolOutcome {
    match (status, raw_is_error) {
        (AcpToolStatus::Failed, _) | (_, true) => ToolOutcome::Error,
        (AcpToolStatus::Completed, false) => ToolOutcome::Ok,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolUpdatePhase {
    InProgress,
    Terminal(AcpToolStatus),
}

impl ToolUpdatePhase {
    fn parse(update: &Value) -> Self {
        match update["status"].as_str() {
            Some("completed") => Self::Terminal(AcpToolStatus::Completed),
            Some("failed") => Self::Terminal(AcpToolStatus::Failed),
            _ => Self::InProgress,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum AcpToolOutput {
    RawText(String),
    AcpContent(String),
    RawJson(String),
}

impl AcpToolOutput {
    fn parse(update: &Value) -> Option<Self> {
        if let Some(raw) = update.get("rawOutput") {
            if let Some(text) = raw_output_text(raw) {
                return Some(Self::RawText(text));
            }
        }
        if let Some(content) = update.get("content").and_then(acp_content_text) {
            return Some(Self::AcpContent(content));
        }
        update
            .get("rawOutput")
            .and_then(raw_output_json)
            .map(Self::RawJson)
    }

    fn into_string(self) -> String {
        match self {
            Self::RawText(text) | Self::AcpContent(text) | Self::RawJson(text) => text,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ToolPayload {
    output: Option<AcpToolOutput>,
    is_error: bool,
    fx_mcp: Option<ToolName>,
}

impl ToolPayload {
    fn parse(update: &Value) -> Self {
        Self {
            output: AcpToolOutput::parse(update),
            is_error: update["rawOutput"]["isError"].as_bool() == Some(true),
            fx_mcp: fx_mcp::identity(update),
        }
    }

    fn is_empty(&self) -> bool {
        self.output.is_none() && !self.is_error && self.fx_mcp.is_none()
    }

    fn merge(self, newer: Self) -> Self {
        Self {
            output: newer.output.or(self.output),
            is_error: self.is_error || newer.is_error,
            fx_mcp: newer.fx_mcp.or(self.fx_mcp),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedToolUpdate {
    id: Option<ToolCallId>,
    phase: ToolUpdatePhase,
    payload: ToolPayload,
}

impl ParsedToolUpdate {
    fn parse(update: &Value) -> Option<Self> {
        (update["sessionUpdate"].as_str() == Some("tool_call_update")).then(|| Self {
            id: parse_tool_call_id(update),
            phase: ToolUpdatePhase::parse(update),
            payload: ToolPayload::parse(update),
        })
    }

    fn into_result(self, prior: Option<ToolPayload>) -> Option<ToolResult> {
        let ToolUpdatePhase::Terminal(status) = self.phase else {
            return None;
        };
        let payload = match prior {
            Some(prior) => prior.merge(self.payload),
            None => self.payload,
        };
        let payload = fx_mcp::unwrap_payload(payload);
        let outcome = to_stream_outcome(status, payload.is_error);
        let output = payload
            .output
            .and_then(|out| ToolOutput::new(out.into_string()));
        Some(ToolResult::visible(self.id, outcome, output))
    }
}

fn non_empty(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

fn raw_output_text(raw: &Value) -> Option<String> {
    match raw {
        Value::String(text) => non_empty(text),
        Value::Array(items) => content_blocks_text(items),
        Value::Object(map) => {
            if let Some(content) = map.get("content") {
                return acp_content_text(content);
            }
            if let Some(output) = map.get("output").and_then(Value::as_str) {
                return non_empty(output);
            }
            if map.get("type").and_then(Value::as_str) == Some("text") {
                return map.get("text").and_then(Value::as_str).and_then(non_empty);
            }
            if map.len() == 1 {
                return ["text", "result", "error"]
                    .iter()
                    .find_map(|key| map.get(*key).and_then(Value::as_str).and_then(non_empty));
            }
            None
        }
        _ => None,
    }
}

fn acp_content_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => non_empty(text),
        Value::Array(items) => content_blocks_text(items),
        Value::Object(_) => content_block_text(value),
        _ => None,
    }
}

fn content_blocks_text(items: &[Value]) -> Option<String> {
    let parts: Vec<String> = items.iter().filter_map(content_block_text).collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

fn content_block_text(item: &Value) -> Option<String> {
    if let Some(text) = item.as_str() {
        return non_empty(text);
    }
    let kind = item.get("type").and_then(Value::as_str);
    match kind {
        Some("content") => item.get("content").and_then(content_block_text),
        Some("diff") => item
            .get("path")
            .and_then(Value::as_str)
            .filter(|path| !path.is_empty())
            .map(|path| format!("[diff: {path}]")),
        Some("terminal") => None,
        Some("resource") => item
            .get("resource")
            .and_then(|res| res.get("text").and_then(Value::as_str))
            .and_then(non_empty)
            .or_else(|| Some("[resource]".to_string())),
        Some("resource_link") => item
            .get("name")
            .or_else(|| item.get("uri"))
            .and_then(Value::as_str)
            .and_then(non_empty)
            .or_else(|| Some("[resource_link]".to_string())),
        _ => match (item.get("text").and_then(Value::as_str), kind) {
            (Some(text), _) => non_empty(text),
            (None, Some(kind)) => Some(format!("[{kind}]")),
            (None, None) => None,
        },
    }
}

fn raw_output_json(raw: &Value) -> Option<String> {
    match raw {
        Value::Null => None,
        Value::String(text) => non_empty(text),
        Value::Array(items) if items.is_empty() => None,
        Value::Object(map)
            if map.is_empty()
                || map.contains_key("content")
                || map.get("output").is_some_and(Value::is_string) =>
        {
            None
        }
        other => Some(other.to_string()),
    }
}

fn tool_result_event(result: ToolResult) -> StreamEvent {
    StreamEvent::User(UserEvent {
        message: UserMessage {
            id: None,
            content: vec![result],
        },
    })
}

fn update_events(update: &Value) -> Vec<StreamEvent> {
    match update["sessionUpdate"].as_str() {
        Some("agent_message_chunk") => update["content"]["text"]
            .as_str()
            .map(|text| {
                assistant(ContentBlock::Text {
                    text: text.to_string(),
                })
            })
            .into_iter()
            .collect(),
        Some("tool_call") => {
            let Some(id) = parse_tool_call_id(update) else {
                return Vec::new();
            };
            vec![assistant(ContentBlock::ToolUse {
                id,
                name: ToolName::from_acp(
                    ["name", "title", "kind"]
                        .iter()
                        .find_map(|key| update[*key].as_str())
                        .unwrap_or("tool"),
                ),
                input: update.get("rawInput").cloned().unwrap_or_else(|| json!({})),
            })]
        }
        Some("tool_call_update") => ParsedToolUpdate::parse(update)
            .and_then(|parsed| parsed.into_result(None))
            .map(tool_result_event)
            .into_iter()
            .collect(),
        Some("usage_update") => update["used"]
            .as_u64()
            .map(|used| {
                vec![StreamEvent::Assistant(AssistantEvent {
                    message: AssistantMessage {
                        id: None,
                        content: Vec::new(),
                        model: None,
                        stop_reason: None,
                        usage: Some(Usage {
                            input_tokens: used,
                            output_tokens: 0,
                            cache_read_input_tokens: None,
                            cache_creation_input_tokens: None,
                            cache_creation: None,
                            output_tokens_details: None,
                        }),
                    },
                })]
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn assistant(block: ContentBlock) -> StreamEvent {
    StreamEvent::Assistant(AssistantEvent {
        message: AssistantMessage {
            id: None,
            content: vec![block],
            model: None,
            stop_reason: None,
            usage: None,
        },
    })
}

fn claude_usage(raw: &AgyUsage) -> Option<Usage> {
    let usage = agy_turn_usage(raw).ok().flatten()?;
    Some(Usage {
        input_tokens: usage.input_uncached,
        output_tokens: usage.output,
        cache_read_input_tokens: Some(usage.cache_read),
        cache_creation_input_tokens: Some(usage.cache_writes.iter().map(|w| w.tokens).sum()),
        cache_creation: None,
        output_tokens_details: usage.reasoning.map(|n| OutputTokensDetails {
            thinking_tokens: Some(n),
        }),
    })
}

pub fn claude_tool_name(name: &str) -> String {
    ToolName::from_acp(name).as_wire_name().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(update: Value) -> StreamEvent {
        let mut events = agy_stream_events(&AgyEvent::Update(&update));
        assert_eq!(events.len(), 1, "{events:?}");
        events.remove(0)
    }

    fn blocks(event: StreamEvent) -> Vec<ContentBlock> {
        match event {
            StreamEvent::Assistant(assistant) => assistant.message.content,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn message_chunk_becomes_text() {
        let event = one(
            json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "hi"}}),
        );
        assert_eq!(blocks(event), [ContentBlock::Text { text: "hi".into() }]);
    }

    #[test]
    fn thought_chunk_adds_no_reply_text() {
        let update = json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "hmm"}});
        assert!(agy_stream_events(&AgyEvent::Update(&update)).is_empty());
    }

    #[test]
    fn tool_call_becomes_tool_use_with_claude_name() {
        let event = one(
            json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "name": "mcp_ralph-worker_report", "rawInput": {"text": "x"}}),
        );
        assert_eq!(
            blocks(event),
            [ContentBlock::ToolUse {
                id: ToolCallId::parse("c1").unwrap(),
                name: ToolName::Mcp {
                    server: "ralph-worker".to_string(),
                    tool: "report".to_string(),
                },
                input: json!({"text": "x"}),
            }]
        );
    }

    #[test]
    fn failed_update_becomes_error_tool_result() {
        let event = one(
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "failed", "rawOutput": {"output": "boom"}}),
        );
        let StreamEvent::User(user) = event else {
            panic!()
        };
        let [result] = user.message.content.as_slice() else {
            panic!()
        };
        assert_eq!(
            result.tool_use_id.as_ref().map(ToolCallId::as_str),
            Some("c1")
        );
        assert_eq!(result.output(), Some("boom"));
        assert!(result.is_error());
    }

    #[test]
    fn completed_update_is_not_an_error_and_in_progress_is_silent() {
        let done = one(
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed"}),
        );
        assert!(matches!(done, StreamEvent::User(user) if !user.message.content[0].is_error()));
        let running = json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "in_progress"});
        assert!(agy_stream_events(&AgyEvent::Update(&running)).is_empty());
    }

    #[test]
    fn agy_mcp_name_maps_to_claude_form() {
        assert_eq!(
            claude_tool_name("mcp_ralph-worker_set_status"),
            "mcp__ralph-worker__set_status"
        );
        assert_eq!(claude_tool_name("mcp_srv_a_b_c"), "mcp__srv__a_b_c");
        assert_eq!(claude_tool_name("run_command"), "run_command");
        assert_eq!(claude_tool_name("mcp_noTool"), "mcp_noTool");
    }

    #[test]
    fn agy_done_preserves_thought_inside_output() {
        let usage = AgyUsage {
            total: 120,
            input: 100,
            output: 20,
            read: None,
            write: None,
            thought: Some(5),
        };
        let events = agy_stream_events(&AgyEvent::Done {
            stop_reason: StopReason::EndTurn,
            usage: Some(&usage),
        });
        let [StreamEvent::Result(result)] = events.as_slice() else {
            panic!("{events:?}")
        };
        assert_eq!(result.get_cost_usd(), None);
        assert_eq!(result.terminal_reason, Some(TerminalReason::EndTurn));
        let tokens = result
            .usage
            .as_ref()
            .map(|u| (u.input_tokens, u.output_tokens));
        assert_eq!(tokens, Some((100, 20)));
        assert_eq!(
            result
                .usage
                .as_ref()
                .and_then(|u| u.output_tokens_details.as_ref())
                .and_then(|d| d.thinking_tokens),
            Some(5)
        );
    }

    #[test]
    fn stop_reason_parses_known_and_keeps_other() {
        for (raw, parsed) in [
            ("end_turn", StopReason::EndTurn),
            ("max_tokens", StopReason::MaxTokens),
            ("max_turn_requests", StopReason::MaxTurnRequests),
            ("refusal", StopReason::Refusal),
            ("cancelled", StopReason::Cancelled),
            ("weird", StopReason::Other("weird".to_string())),
        ] {
            assert_eq!(StopReason::parse(raw), parsed);
            assert_eq!(parsed.as_str(), raw);
        }
    }

    #[test]
    fn usage_update_feeds_the_context_readout() {
        let event = one(json!({"sessionUpdate": "usage_update", "used": 53000, "size": 1000000}));
        let costs = crate::stream::extract_costs_from_events_or_default(&[event]);
        assert_eq!(costs.context_tokens, Some(53000));
    }

    fn result_of(update: Value) -> ToolResult {
        let StreamEvent::User(mut user) = one(update) else {
            panic!("expected user tool result event");
        };
        assert_eq!(user.message.content.len(), 1);
        user.message.content.remove(0)
    }

    #[test]
    fn mcp_call_tool_result_in_raw_output_becomes_text_and_error() {
        let ok = result_of(json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "c1",
            "status": "completed",
            "rawOutput": {
                "content": [{"type": "text", "text": "#1 · user · 2026-12-01 · hit"}],
                "isError": false
            }
        }));
        assert_eq!(ok.output(), Some("#1 · user · 2026-12-01 · hit"));
        assert!(!ok.is_error());

        let err = result_of(json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "c2",
            "status": "completed",
            "rawOutput": {
                "content": [{"type": "text", "text": "invalid query"}],
                "isError": true
            }
        }));
        assert_eq!(err.output(), Some("invalid query"));
        assert!(err.is_error());
    }

    #[test]
    fn acp_tool_call_content_beats_metadata_raw_output() {
        let result = result_of(json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "c1",
            "status": "completed",
            "rawOutput": {"exitCode": 0},
            "content": [
                {"type": "content", "content": {"type": "text", "text": "first line"}},
                {"type": "content", "content": {"type": "text", "text": "second line"}}
            ]
        }));
        assert_eq!(result.output(), Some("first line\nsecond line"));
        assert!(!result.is_error());
    }

    #[test]
    fn string_and_array_raw_output_become_text() {
        let plain = result_of(json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "c1",
            "status": "completed",
            "rawOutput": "no hits for query"
        }));
        assert_eq!(plain.output(), Some("no hits for query"));

        let blocks = result_of(json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "c2",
            "status": "completed",
            "rawOutput": [
                {"type": "text", "text": "row 1"},
                {"type": "image", "mimeType": "image/png", "data": "abc"}
            ]
        }));
        assert_eq!(blocks.output(), Some("row 1\n[image]"));
    }

    #[test]
    fn multi_field_json_raw_output_stays_json_for_script_tools() {
        let result = result_of(json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "c1",
            "status": "completed",
            "rawOutput": {"logs": ["a"], "result": "done"}
        }));
        assert_eq!(result.output(), Some(r#"{"logs":["a"],"result":"done"}"#));
    }

    #[test]
    fn acp_tool_output_tiers_id_and_phase_parse_once() {
        assert_eq!(
            parse_tool_call_id(&json!({"toolCallId": "c1"})),
            ToolCallId::parse("c1")
        );
        assert_eq!(parse_tool_call_id(&json!({"toolCallId": ""})), None);
        assert_eq!(parse_tool_call_id(&json!({})), None);

        assert_eq!(
            ToolUpdatePhase::parse(&json!({"status": "completed"})),
            ToolUpdatePhase::Terminal(AcpToolStatus::Completed)
        );
        assert_eq!(
            ToolUpdatePhase::parse(&json!({"status": "failed"})),
            ToolUpdatePhase::Terminal(AcpToolStatus::Failed)
        );
        assert_eq!(
            ToolUpdatePhase::parse(&json!({"status": "in_progress"})),
            ToolUpdatePhase::InProgress
        );
        assert_eq!(
            ToolUpdatePhase::parse(&json!({})),
            ToolUpdatePhase::InProgress
        );

        assert_eq!(
            AcpToolOutput::parse(&json!({"rawOutput": {"output": "ok"}})),
            Some(AcpToolOutput::RawText("ok".into()))
        );
        assert_eq!(
            AcpToolOutput::parse(&json!({"rawOutput": {"result": "single"}})),
            Some(AcpToolOutput::RawText("single".into()))
        );
        assert_eq!(
            AcpToolOutput::parse(&json!({
                "rawOutput": {"exitCode": 0},
                "content": [{"type": "content", "content": {"type": "text", "text": "shown"}}]
            })),
            Some(AcpToolOutput::AcpContent("shown".into()))
        );
        assert_eq!(
            AcpToolOutput::parse(&json!({"rawOutput": {"logs": ["a"], "result": "done"}})),
            Some(AcpToolOutput::RawJson(
                r#"{"logs":["a"],"result":"done"}"#.into()
            ))
        );
        assert_eq!(
            AcpToolOutput::parse(&json!({"rawOutput": {"output": ""}})),
            None
        );
        assert_eq!(
            AcpToolOutput::parse(&json!({"rawOutput": {"content": [], "isError": false}})),
            None
        );
        assert_eq!(AcpToolOutput::parse(&json!({"rawOutput": {}})), None);
    }

    #[test]
    fn usage_update_without_used_is_ignored() {
        let update = json!({"sessionUpdate": "usage_update", "size": 1000000});
        assert!(agy_stream_events(&AgyEvent::Update(&update)).is_empty());
    }

    #[test]
    fn tool_call_without_id_is_dropped() {
        let missing = json!({"sessionUpdate": "tool_call", "name": "Read", "rawInput": {}});
        assert!(agy_stream_events(&AgyEvent::Update(&missing)).is_empty());
        let empty = json!({"sessionUpdate": "tool_call", "toolCallId": "", "name": "Read"});
        assert!(agy_stream_events(&AgyEvent::Update(&empty)).is_empty());
    }
}

#[cfg(test)]
mod stream_tests {
    use super::*;

    fn text_of(events: Vec<StreamEvent>) -> Vec<String> {
        events
            .into_iter()
            .flat_map(|event| match event {
                StreamEvent::Assistant(assistant) => assistant.message.content,
                other => panic!("{other:?}"),
            })
            .map(|block| match block {
                ContentBlock::Text { text } => text,
                other => panic!("{other:?}"),
            })
            .collect()
    }

    fn chunk(text: &str) -> Value {
        json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}})
    }

    #[test]
    fn a_partial_line_waits_for_its_end() {
        let mut stream = AgyStream::default();
        assert!(stream.events(&AgyEvent::Update(&chunk("PING-"))).is_empty());
        let ready = stream.events(&AgyEvent::Update(&chunk("1\nrest")));
        assert_eq!(text_of(ready), ["PING-1\n"]);
    }

    #[test]
    fn a_tool_call_releases_the_held_line() {
        let mut stream = AgyStream::default();
        stream.events(&AgyEvent::Update(&chunk("done")));
        let call = json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "name": "Read"});
        let events = stream.events(&AgyEvent::Update(&call));
        assert_eq!(events.len(), 2, "{events:?}");
        assert_eq!(text_of(events[..1].to_vec()), ["done"]);
    }

    #[test]
    fn an_open_fence_waits_for_its_close() {
        let mut stream = AgyStream::default();
        let opened = stream.events(&AgyEvent::Update(&chunk("intro\n```rust\nfn a() {}\n")));
        assert_eq!(text_of(opened), ["intro\n"]);
        let closed = stream.events(&AgyEvent::Update(&chunk("```\nafter\n")));
        assert_eq!(text_of(closed), ["```rust\nfn a() {}\n```\nafter\n"]);
    }

    #[test]
    fn trailing_table_rows_wait_for_the_next_line() {
        let mut stream = AgyStream::default();
        let rows = stream.events(&AgyEvent::Update(&chunk("head\n| a | b |\n|---|---|\n")));
        assert_eq!(text_of(rows), ["head\n"]);
        let ended = stream.events(&AgyEvent::Update(&chunk("| 1 | 2 |\nnext\n")));
        assert_eq!(text_of(ended), ["| a | b |\n|---|---|\n| 1 | 2 |\nnext\n"]);
    }

    #[test]
    fn a_usage_update_keeps_the_line_open() {
        let mut stream = AgyStream::default();
        stream.events(&AgyEvent::Update(&chunk("inter")));
        let usage = json!({"sessionUpdate": "usage_update", "used": 5});
        let events = stream.events(&AgyEvent::Update(&usage));
        assert!(text_of(events).is_empty());
        let ready = stream.events(&AgyEvent::Update(&chunk("rupt\n")));
        assert_eq!(text_of(ready), ["interrupt\n"]);
    }

    fn models(events: &[StreamEvent]) -> Vec<Option<ModelName>> {
        events
            .iter()
            .filter_map(|event| match event {
                StreamEvent::System(system) if system.is_init() => Some(system.model.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn acp_init_event_names_the_live_model() {
        let event = acp_init_event("gemini-4-neon-high");
        assert_eq!(models(&[event]), [ModelName::parse("gemini-4-neon-high")]);
    }

    #[test]
    fn the_init_event_comes_once_per_turn_before_the_first_text() {
        let mut stream = AgyStream::for_model("gemini-4-neon-high");
        let first = stream.events(&AgyEvent::Update(&chunk("one\n")));
        assert_eq!(models(&first), [ModelName::parse("gemini-4-neon-high")]);
        assert!(matches!(first[0], StreamEvent::System(_)), "{first:?}");
        assert_eq!(text_of(first[1..].to_vec()), ["one\n"]);
        let second = stream.events(&AgyEvent::Update(&chunk("two\n")));
        assert!(models(&second).is_empty(), "{second:?}");
    }

    #[test]
    fn split_updates_merge_output_and_error_until_completed() {
        let mut stream = AgyStream::default();
        let in_progress = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "c1",
            "status": "in_progress",
            "content": [{"type": "content", "content": {"type": "text", "text": "2 hits"}}]
        });
        assert!(stream.events(&AgyEvent::Update(&in_progress)).is_empty());
        let done =
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed"});
        let events = stream.events(&AgyEvent::Update(&done));
        let [StreamEvent::User(user)] = events.as_slice() else {
            panic!("expected user tool result: {events:?}");
        };
        assert_eq!(user.message.content[0].output(), Some("2 hits"));
        assert!(!user.message.content[0].is_error());

        let err_progress = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "c2",
            "status": "in_progress",
            "rawOutput": {"content": [{"type": "text", "text": "bad query"}], "isError": true}
        });
        assert!(stream.events(&AgyEvent::Update(&err_progress)).is_empty());
        let err_done =
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "c2", "status": "completed"});
        let events = stream.events(&AgyEvent::Update(&err_done));
        let [StreamEvent::User(user)] = events.as_slice() else {
            panic!("expected user tool result: {events:?}");
        };
        assert_eq!(user.message.content[0].output(), Some("bad query"));
        assert!(user.message.content[0].is_error());

        let leaked = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "c3",
            "status": "in_progress",
            "rawOutput": "stale"
        });
        assert!(stream.events(&AgyEvent::Update(&leaked)).is_empty());
        let _ = stream.events(&AgyEvent::Done {
            stop_reason: StopReason::EndTurn,
            usage: None,
        });
        let fresh =
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "c3", "status": "completed"});
        let events = stream.events(&AgyEvent::Update(&fresh));
        let [StreamEvent::User(user)] = events.as_slice() else {
            panic!("expected user tool result: {events:?}");
        };
        assert_eq!(user.message.content[0].output(), None);
    }

    #[test]
    fn a_default_stream_sends_no_init_event() {
        let mut stream = AgyStream::default();
        let events = stream.events(&AgyEvent::Update(&chunk("one\n")));
        assert!(models(&events).is_empty(), "{events:?}");
    }
}
