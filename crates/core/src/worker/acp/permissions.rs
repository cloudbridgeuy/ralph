use super::{claude_tool_name, REPORT_TOOL};
use crate::worker::{
    encode_summary_detail, extract_summary_detail, mcptools_gate, BlockedContent, Choice, Classes,
    ClaudePermission, GateCall, Grants, PermissionMode, PermissionOption, SERVER_NAME,
};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgyAskAction {
    AllowOnce,
    Deny,
    Prompt(Classes),
}

pub fn agy_ask_action(
    mode: PermissionMode,
    grants: Grants,
    ask: &ClaudePermission,
    cancelled: bool,
) -> AgyAskAction {
    if cancelled {
        return AgyAskAction::Deny;
    }
    let mut normalized = ask.clone();
    normalized.content.tool = claude_tool_name(&ask.content.tool);
    let has_allow_once = ask
        .content
        .options
        .iter()
        .any(|option| option.kind == "allow_once");
    match mcptools_gate(grants, &normalized) {
        GateCall::Deny => AgyAskAction::Deny,
        GateCall::Allow if has_allow_once => AgyAskAction::AllowOnce,
        GateCall::Allow => AgyAskAction::Prompt(Classes::default()),
        GateCall::Prompt(_) if mode == PermissionMode::Yolo && has_allow_once => {
            AgyAskAction::AllowOnce
        }
        GateCall::Prompt(missing) => AgyAskAction::Prompt(missing),
        GateCall::Other if mode == PermissionMode::Yolo && has_allow_once => {
            AgyAskAction::AllowOnce
        }
        GateCall::Other => AgyAskAction::Prompt(Classes::default()),
    }
}

pub fn acp_answer_choice(choice: Choice, missing: Classes) -> Choice {
    if choice == Choice::AllowAlways && missing != Classes::default() {
        Choice::AllowOnce
    } else {
        choice
    }
}

pub fn permission_content(request: &Value) -> BlockedContent {
    let call = &request["toolCall"];
    let text = |key: &str| call[key].as_str().filter(|text| !text.trim().is_empty());
    let tool = text("name").or_else(|| text("kind")).unwrap_or("tool");
    let title = text("title").unwrap_or("permission requested");
    let summary = if call["rawInput"].is_object() && call["rawInput"]["toolSummary"].is_string() {
        let (headline, detail) = extract_summary_detail(tool, title, &call["rawInput"]);
        encode_summary_detail(&headline, detail.as_deref())
    } else {
        title.to_string()
    };
    let options = request
        .get("options")
        .and_then(|options| serde_json::from_value(options.clone()).ok())
        .unwrap_or_default();
    BlockedContent {
        request_id: String::new(),
        tool: tool.to_string(),
        summary,
        options,
        pending: Vec::new(),
    }
}

fn report_tool_label() -> String {
    format!("{SERVER_NAME}-{REPORT_TOOL}: {REPORT_TOOL}")
}

pub fn auto_allow_option(
    mode: PermissionMode,
    content: &BlockedContent,
) -> Option<&PermissionOption> {
    let label = report_tool_label();
    let is_report = content.tool.trim() == label || content.summary.trim() == label;
    (mode == PermissionMode::Yolo || is_report)
        .then(|| {
            content
                .options
                .iter()
                .find(|option| option.kind == "allow_once")
        })
        .flatten()
}

pub fn agy_auto_allow_option<'a>(
    request: &Value,
    content: &'a BlockedContent,
) -> Option<&'a PermissionOption> {
    let call = &request["toolCall"];
    let matches = [
        ("report", "mcp_ralph-worker_report"),
        ("set_status", "mcp_ralph-worker_set_status"),
    ]
    .iter()
    .any(|(tool, qualified)| {
        let name = call.get("name");
        let server = call.get("server");
        let actual_tool = call.get("tool");
        name.is_none_or(|value| value == *qualified || value == *tool)
            && server.is_none_or(|value| value == "ralph-worker")
            && actual_tool.is_none_or(|value| value == *tool)
            && (name.is_some_and(|value| value == *qualified)
                || (server.is_some() && (name.is_some() || actual_tool.is_some())))
    });
    matches
        .then(|| {
            content
                .options
                .iter()
                .find(|option| option.kind == "allow_once")
        })
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn agy_worker_report_is_allowed_by_identity() {
        let request = json!({"toolCall": {"name": "mcp_ralph-worker_report"}, "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]});
        assert!(agy_auto_allow_option(&request, &permission_content(&request)).is_some());
    }

    fn options() -> Vec<PermissionOption> {
        vec![
            PermissionOption {
                option_id: "allow-once".into(),
                name: "Allow once".into(),
                kind: "allow_once".into(),
            },
            PermissionOption {
                option_id: "reject-once".into(),
                name: "Reject".into(),
                kind: "reject_once".into(),
            },
        ]
    }

    #[test]
    fn permission_content_reads_tool_summary_and_options() {
        let request = json!({
            "sessionId": "s",
            "toolCall": {"toolCallId": "t", "name": "shell", "kind": "execute", "title": "Run ls"},
            "options": [{"optionId": "allow-once", "name": "Allow once", "kind": "allow_once"}]
        });
        let content = permission_content(&request);
        assert_eq!(content.tool, "shell");
        assert_eq!(content.summary, "Run ls");
        assert_eq!(content.options[0].option_id, "allow-once");
        let rendered: Value = serde_json::from_str(&content.render()).unwrap();
        assert_eq!(rendered["options"][0]["optionId"], "allow-once");
        assert_eq!(rendered["options"][0]["kind"], "allow_once");
        assert!(rendered.get("pending").is_none());
    }

    #[test]
    fn permission_content_surfaces_tool_summary_and_command_from_raw_input() {
        let request = json!({
            "toolCall": {
                "name": "run_command",
                "title": "git status && git log",
                "rawInput": {
                    "CommandLine": "git status && git log",
                    "WaitMsBeforeAsync": 5000,
                    "toolSummary": "Check git history"
                }
            },
            "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]
        });
        let content = permission_content(&request);
        assert_eq!(content.summary, "Check git history\ngit status && git log");
    }

    #[test]
    fn permission_content_falls_back_when_fields_are_missing() {
        let content = permission_content(&json!({"toolCall": {"kind": "edit"}}));
        assert_eq!(content.tool, "edit");
        assert_eq!(content.summary, "permission requested");
        assert!(content.options.is_empty());
        assert_eq!(permission_content(&json!({})).tool, "tool");
    }

    fn report_content(tool: &str, summary: &str) -> BlockedContent {
        BlockedContent {
            request_id: "r".into(),
            tool: tool.into(),
            summary: summary.into(),
            options: options(),
            pending: Vec::new(),
        }
    }

    #[test]
    fn only_the_worker_report_tool_is_auto_allowed() {
        let report = report_content("report", "ralph-worker-report: report");
        assert_eq!(
            auto_allow_option(ASK, &report).map(|o| o.option_id.as_str()),
            Some("allow-once")
        );
        let by_tool = report_content("ralph-worker-report: report", "x");
        assert!(auto_allow_option(ASK, &by_tool).is_some());
        assert!(auto_allow_option(ASK, &report_content("shell", "Run ls")).is_none());
        assert!(
            auto_allow_option(ASK, &report_content("x", "other-server-report: report")).is_none()
        );
        assert!(auto_allow_option(ASK, &report_content("x", "ralph-chat-reply: reply")).is_none());
    }

    const ASK: PermissionMode = PermissionMode::Ask;
    const YOLO: PermissionMode = PermissionMode::Yolo;

    #[test]
    fn yolo_allows_any_request_with_allow_once_only() {
        let shell = report_content("shell", "Run ls");
        assert_eq!(
            auto_allow_option(YOLO, &shell).map(|o| o.option_id.as_str()),
            Some("allow-once")
        );
    }

    #[test]
    fn yolo_without_allow_once_waits_and_never_picks_allow_always() {
        let mut content = report_content("shell", "Run ls");
        content.options.push(PermissionOption {
            option_id: "allow-always".into(),
            name: "Always".into(),
            kind: "allow_always".into(),
        });
        content.options.retain(|o| o.kind != "allow_once");
        assert!(auto_allow_option(YOLO, &content).is_none());
    }

    #[test]
    fn report_without_an_allow_once_option_still_waits() {
        let mut content = report_content("x", "ralph-worker-report: report");
        content.options.retain(|o| o.kind != "allow_once");
        assert!(auto_allow_option(ASK, &content).is_none());
    }

    fn chat_ask(tool: &str, input: Value) -> ClaudePermission {
        ClaudePermission {
            content: report_content(tool, tool),
            input,
        }
    }

    #[test]
    fn agy_chat_allows_mcptools_reads_and_granted_writes_and_prompts_missing_classes() {
        let writes = Classes {
            writes: true,
            spend: false,
        };
        let read = chat_ask("mcp_mcptools_execute", json!({"allowWrites": false}));
        assert_eq!(
            agy_ask_action(ASK, Grants::default(), &read, false),
            AgyAskAction::AllowOnce
        );
        let malformed = chat_ask("mcp_mcptools_call_tool", json!({"allowWrites": "yes"}));
        assert_eq!(
            agy_ask_action(ASK, Grants::for_mode(YOLO), &malformed, false),
            AgyAskAction::Deny
        );
        let elevated = chat_ask("mcp_mcptools_execute", json!({"allowWrites": true}));
        assert_eq!(
            agy_ask_action(ASK, Grants::default(), &elevated, false),
            AgyAskAction::Prompt(writes)
        );
        assert_eq!(
            agy_ask_action(ASK, Grants::for_mode(YOLO), &elevated, false),
            AgyAskAction::AllowOnce
        );
        assert_eq!(
            agy_ask_action(ASK, Grants::from(writes), &elevated, false),
            AgyAskAction::AllowOnce
        );
        assert_eq!(
            agy_ask_action(ASK, Grants::for_mode(YOLO), &elevated, true),
            AgyAskAction::Deny
        );
        let shell = chat_ask("run_command", json!({"command": "ls"}));
        assert_eq!(
            agy_ask_action(ASK, Grants::for_mode(YOLO), &shell, false),
            AgyAskAction::Prompt(Classes::default())
        );
    }

    #[test]
    fn agy_chat_yolo_allows_plain_tools_with_allow_once_only() {
        let shell = chat_ask("run_command", json!({"CommandLine": "git status"}));
        assert_eq!(
            agy_ask_action(YOLO, Grants::for_mode(YOLO), &shell, false),
            AgyAskAction::AllowOnce
        );
        let elevated = chat_ask("mcp_mcptools_execute", json!({"allowWrites": true}));
        assert_eq!(
            agy_ask_action(YOLO, Grants::default(), &elevated, false),
            AgyAskAction::AllowOnce
        );
        let mut always_only = shell;
        always_only.content.options = vec![
            PermissionOption {
                option_id: "allow-always".into(),
                name: "Always".into(),
                kind: "allow_always".into(),
            },
            PermissionOption {
                option_id: "reject-once".into(),
                name: "Reject".into(),
                kind: "reject_once".into(),
            },
        ];
        assert_eq!(
            agy_ask_action(YOLO, Grants::for_mode(YOLO), &always_only, false),
            AgyAskAction::Prompt(Classes::default())
        );
    }

    #[test]
    fn agy_chat_yolo_still_denies_cancelled_and_malformed_mcptools() {
        let shell = chat_ask("run_command", json!({"CommandLine": "ls"}));
        assert_eq!(
            agy_ask_action(YOLO, Grants::for_mode(YOLO), &shell, true),
            AgyAskAction::Deny
        );
        let malformed = chat_ask("mcp_mcptools_call_tool", json!({"allowWrites": "yes"}));
        assert_eq!(
            agy_ask_action(YOLO, Grants::for_mode(YOLO), &malformed, false),
            AgyAskAction::Deny
        );
    }

    #[test]
    fn acp_answer_choice_keeps_allow_always_for_plain_tools_and_downgrades_mcptools_classes() {
        let writes = Classes {
            writes: true,
            spend: false,
        };
        assert_eq!(
            acp_answer_choice(Choice::AllowAlways, Classes::default()),
            Choice::AllowAlways
        );
        assert_eq!(
            acp_answer_choice(Choice::AllowAlways, writes),
            Choice::AllowOnce
        );
        assert_eq!(
            acp_answer_choice(Choice::AllowOnce, writes),
            Choice::AllowOnce
        );
        assert_eq!(acp_answer_choice(Choice::Deny, writes), Choice::Deny);
    }
}
