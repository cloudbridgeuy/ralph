use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::stream::{BuiltinTool, ModelName, SubagentName, ToolCallId, ToolInvocation, ToolName};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchMode {
    Sync,
    Async,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SubagentInvocation {
    Spawn {
        agent_type: Option<SubagentName>,
        role: Option<String>,
        description: Option<String>,
        model: Option<ModelName>,
        launch: LaunchMode,
    },
    Message {
        recipient: SubagentName,
        preview: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SubagentResult {
    Launched {
        label: SubagentName,
    },
    Completed {
        label: SubagentName,
        nested_tools: usize,
        summary: Option<String>,
    },
    MessageDelivered {
        recipient: SubagentName,
        summary: Option<String>,
    },
    Failed {
        label: SubagentName,
        summary: Option<String>,
    },
}

fn non_empty_trimmed(input: &Value, key: &str) -> Option<String> {
    let trimmed = input.get(key)?.as_str()?.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

pub(super) fn first_line_preview(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
}

fn parse_model(input: &Value, key: &str) -> Option<ModelName> {
    let raw = non_empty_trimmed(input, key)?;
    (raw != "inherit").then(|| ModelName::parse(&raw)).flatten()
}

pub fn classify_subagent(invocation: &ToolInvocation) -> Option<SubagentInvocation> {
    let input = &invocation.input;
    match &invocation.name {
        ToolName::Builtin(BuiltinTool::Agent | BuiltinTool::Task) => {
            let agent_type =
                non_empty_trimmed(input, "subagent_type").and_then(|s| SubagentName::parse(&s));
            let role = non_empty_trimmed(input, "name");
            let description = non_empty_trimmed(input, "description")
                .or_else(|| non_empty_trimmed(input, "prompt"));
            let model = parse_model(input, "model");
            let launch = if input
                .get("run_in_background")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                LaunchMode::Async
            } else {
                LaunchMode::Sync
            };
            Some(SubagentInvocation::Spawn {
                agent_type,
                role,
                description,
                model,
                launch,
            })
        }
        ToolName::Other(name) if name == "invoke_subagent" => Some(SubagentInvocation::Spawn {
            agent_type: non_empty_trimmed(input, "TypeName").and_then(|s| SubagentName::parse(&s)),
            role: non_empty_trimmed(input, "Role"),
            description: non_empty_trimmed(input, "Prompt"),
            model: parse_model(input, "Model"),
            launch: LaunchMode::Async,
        }),
        ToolName::Other(name) if name == "send_message" => {
            let recipient =
                non_empty_trimmed(input, "Recipient").and_then(|s| SubagentName::parse(&s))?;
            let preview = non_empty_trimmed(input, "Message")
                .as_deref()
                .and_then(first_line_preview);
            Some(SubagentInvocation::Message { recipient, preview })
        }
        _ => None,
    }
}

enum ActiveKind {
    Spawn {
        label: SubagentName,
        launch: LaunchMode,
        nested_tools: usize,
    },
    Message {
        recipient: SubagentName,
    },
}

#[derive(Default)]
pub(super) struct SubagentTracker {
    active: HashMap<ToolCallId, ActiveKind>,
}

impl SubagentTracker {
    pub(super) fn on_invocation(&mut self, id: ToolCallId, call: &SubagentInvocation) {
        let entry = match call {
            SubagentInvocation::Spawn {
                agent_type,
                role,
                launch,
                ..
            } => {
                let label = role
                    .as_deref()
                    .and_then(SubagentName::parse)
                    .or_else(|| agent_type.clone())
                    .unwrap_or_else(SubagentName::fallback);
                ActiveKind::Spawn {
                    label,
                    launch: *launch,
                    nested_tools: 0,
                }
            }
            SubagentInvocation::Message { recipient, .. } => ActiveKind::Message {
                recipient: recipient.clone(),
            },
        };
        self.active.insert(id, entry);
    }

    pub(super) fn on_nested_tools(&mut self, parent_id: &ToolCallId, count: usize) {
        if let Some(ActiveKind::Spawn { nested_tools, .. }) = self.active.get_mut(parent_id) {
            *nested_tools += count;
        }
    }

    pub(super) fn on_result(
        &mut self,
        id: &ToolCallId,
        is_error: bool,
        output: Option<&str>,
    ) -> Option<SubagentResult> {
        let entry = self.active.remove(id)?;
        let summary = output.and_then(first_line_preview);
        Some(match entry {
            ActiveKind::Spawn { label, .. } if is_error => {
                SubagentResult::Failed { label, summary }
            }
            ActiveKind::Spawn {
                label,
                launch: LaunchMode::Async,
                ..
            } => SubagentResult::Launched { label },
            ActiveKind::Spawn {
                label,
                launch: LaunchMode::Sync,
                nested_tools,
            } => SubagentResult::Completed {
                label,
                nested_tools,
                summary,
            },
            ActiveKind::Message { recipient } if is_error => SubagentResult::Failed {
                label: recipient,
                summary,
            },
            ActiveKind::Message { recipient } => {
                SubagentResult::MessageDelivered { recipient, summary }
            }
        })
    }

    pub(super) fn active_spawn_count(&self) -> usize {
        self.active
            .values()
            .filter(|kind| matches!(kind, ActiveKind::Spawn { .. }))
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::blocks::{OutputBlock, ToolInvocationVariant, ToolResultVariant};
    use crate::stream::{parse_stream_line, ParsedLine, StreamEvent};

    #[test]
    fn subagent_variants_round_trip_json_and_reject_invalid_payloads() {
        let name = |s: &str| SubagentName::parse(s).unwrap();
        let blocks = [
            OutputBlock::tool_invocation(
                "Agent",
                ToolInvocationVariant::Subagent {
                    call: SubagentInvocation::Spawn {
                        agent_type: Some(name("evidence-collector")),
                        role: Some("Verifier".into()),
                        description: Some("Check stream".into()),
                        model: ModelName::parse("haiku"),
                        launch: LaunchMode::Sync,
                    },
                },
            ),
            OutputBlock::tool_invocation(
                "send_message",
                ToolInvocationVariant::Subagent {
                    call: SubagentInvocation::Message {
                        recipient: name("conv-1"),
                        preview: None,
                    },
                },
            ),
            OutputBlock::tool_result(
                "invoke_subagent",
                false,
                ToolResultVariant::Subagent {
                    outcome: SubagentResult::Launched {
                        label: name("Ping"),
                    },
                },
            ),
            OutputBlock::tool_result(
                "Agent",
                false,
                ToolResultVariant::Subagent {
                    outcome: SubagentResult::Completed {
                        label: name("evidence-collector"),
                        nested_tools: 3,
                        summary: Some("done".into()),
                    },
                },
            ),
            OutputBlock::tool_result(
                "send_message",
                false,
                ToolResultVariant::Subagent {
                    outcome: SubagentResult::MessageDelivered {
                        recipient: name("conv-1"),
                        summary: None,
                    },
                },
            ),
            OutputBlock::tool_result(
                "Agent",
                true,
                ToolResultVariant::Subagent {
                    outcome: SubagentResult::Failed {
                        label: name("evidence-collector"),
                        summary: Some("timed out".into()),
                    },
                },
            ),
        ];
        for block in &blocks {
            let json = serde_json::to_string(block).unwrap();
            assert_eq!(serde_json::from_str::<OutputBlock>(&json).unwrap(), *block);
        }
        for bad in [
            r#"{"type":"tool_invocation","tool_name":"send_message","invocation_type":"subagent","call":{"kind":"message","recipient":"","preview":null}}"#,
            r#"{"type":"tool_result","tool_name":"Agent","is_error":false,"result_type":"subagent","outcome":{"status":"launched","label":""}}"#,
            r#"{"type":"tool_result","tool_name":"Agent","is_error":false,"result_type":"subagent","outcome":{"status":"bogus","label":"a"}}"#,
            r#"{"type":"tool_invocation","tool_name":"Agent","invocation_type":"subagent","call":{"kind":"spawn","launch":"maybe"}}"#,
        ] {
            assert!(serde_json::from_str::<OutputBlock>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parent_tool_use_id_routes_to_subagent_stream_events_and_round_trips() {
        let assistant = r#"{"type":"assistant","parent_tool_use_id":"toolu_a1","message":{"content":[{"type":"text","text":"sub"}]}}"#;
        let ParsedLine::Event(ev @ StreamEvent::SubagentAssistant { .. }) =
            parse_stream_line(assistant)
        else {
            panic!("expected SubagentAssistant");
        };
        let rt: StreamEvent = serde_json::from_str(&serde_json::to_string(&ev).unwrap()).unwrap();
        assert_eq!(rt, ev);
    }
}
