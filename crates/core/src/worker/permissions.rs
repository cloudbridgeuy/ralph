use crate::chat_answer::AnswerArgs;
use crate::chat_status::{actionable_ids, WorkerState};
use crate::worker::{
    deny_line, permission_card, permission_response, CardContext, ClaudePermission, Report,
    WorkerId, ALLOW_ONCE,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOption {
    pub option_id: String,
    pub name: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockedContent {
    pub request_id: String,
    pub tool: String,
    pub summary: String,
    pub options: Vec<PermissionOption>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum McptoolsDecision {
    Read,
    Elevated(Classes),
    Deny,
    Other,
}

pub const ALLOW_ALWAYS: &str = "allow_always";

pub fn offer_allow_always(mut ask: ClaudePermission) -> ClaudePermission {
    if matches!(mcptools_decision(&ask), McptoolsDecision::Elevated(_)) {
        ask.content.options.push(PermissionOption {
            option_id: ALLOW_ALWAYS.to_string(),
            name: "Always allow".to_string(),
            kind: "allow_always".to_string(),
        });
    }
    ask
}

fn is_assignment(token: &str) -> bool {
    token.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn segment_classes(segment: &str) -> Option<Classes> {
    let mut tokens = segment
        .split_whitespace()
        .skip_while(|token| *token == "env" || is_assignment(token));
    (tokens.next() == Some("mcptools")).then(|| {
        let spend = tokens.next() == Some("images");
        Classes {
            writes: !spend,
            spend,
        }
    })
}

fn bash_mcptools_classes(command: &str) -> Option<Classes> {
    command
        .split(['&', '|', ';', '\n'])
        .filter_map(segment_classes)
        .reduce(|a, b| Classes {
            writes: a.writes || b.writes,
            spend: a.spend || b.spend,
        })
}

pub fn mcptools_decision(ask: &ClaudePermission) -> McptoolsDecision {
    if ask.content.tool == "Bash" {
        return ask
            .input
            .get("command")
            .and_then(serde_json::Value::as_str)
            .and_then(bash_mcptools_classes)
            .map_or(McptoolsDecision::Other, McptoolsDecision::Elevated);
    }
    if !matches!(
        ask.content.tool.as_str(),
        "mcp__mcptools__execute" | "mcp__mcptools__call_tool"
    ) {
        return McptoolsDecision::Other;
    }
    let flags = [ask.input.get("allowWrites"), ask.input.get("allowSpend")];
    if flags
        .iter()
        .any(|flag| !matches!(flag, None | Some(serde_json::Value::Bool(_))))
    {
        return McptoolsDecision::Deny;
    }
    let set =
        |flag: Option<&serde_json::Value>| matches!(flag, Some(serde_json::Value::Bool(true)));
    let classes = Classes {
        writes: set(flags[0]),
        spend: set(flags[1]),
    };
    if classes == Classes::default() {
        McptoolsDecision::Read
    } else {
        McptoolsDecision::Elevated(classes)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Classes {
    pub writes: bool,
    pub spend: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grants {
    #[serde(default)]
    pub writes: bool,
    #[serde(default)]
    pub spend: bool,
}

impl Grants {
    pub fn for_mode(mode: PermissionMode) -> Grants {
        let granted = mode == PermissionMode::Yolo;
        Grants {
            writes: granted,
            spend: granted,
        }
    }

    fn missing(self, needed: Classes) -> Classes {
        Classes {
            writes: needed.writes && !self.writes,
            spend: needed.spend && !self.spend,
        }
    }

    pub fn union(self, other: Grants) -> Grants {
        Grants {
            writes: self.writes || other.writes,
            spend: self.spend || other.spend,
        }
    }
}

pub fn parse_grants(text: Option<&str>) -> (Grants, Option<String>) {
    match text.map(serde_json::from_str::<Grants>) {
        None => (Grants::default(), None),
        Some(Ok(grants)) => (grants, None),
        Some(Err(e)) => (
            Grants::default(),
            Some(format!("unreadable mcptools grants: {e}; no saved grants")),
        ),
    }
}

impl From<Classes> for Grants {
    fn from(classes: Classes) -> Grants {
        Grants {
            writes: classes.writes,
            spend: classes.spend,
        }
    }
}

pub fn merged_grants(existing: Option<&str>, added: Classes) -> (String, Option<String>) {
    let (saved, warning) = parse_grants(existing);
    (json!(saved.union(added.into())).to_string(), warning)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    AllowOnce,
    Deny,
    AllowAlways,
}

impl Choice {
    pub fn from_key(line: &str) -> Option<Choice> {
        match line.trim().to_ascii_lowercase().as_str() {
            "y" => Some(Choice::AllowOnce),
            "n" => Some(Choice::Deny),
            "a" => Some(Choice::AllowAlways),
            _ => None,
        }
    }

    pub fn from_option(option: &str) -> Option<Choice> {
        [Choice::AllowOnce, Choice::Deny, Choice::AllowAlways]
            .into_iter()
            .find(|choice| choice.option_id() == option)
    }

    pub fn option_id(self) -> &'static str {
        match self {
            Choice::AllowOnce => "allow_once",
            Choice::Deny => "deny",
            Choice::AllowAlways => "allow_always",
        }
    }
}

pub fn classes_label(classes: Classes) -> &'static str {
    match (classes.writes, classes.spend) {
        (true, true) => "writes and spend",
        (true, false) => "writes",
        (false, true) => "spend",
        (false, false) => "",
    }
}

pub fn answer_message(choice: Choice, classes: Classes, saved_to: Option<&str>) -> String {
    let label = classes_label(classes);
    match (choice, saved_to) {
        (Choice::AllowOnce, _) => "Allowed once.".into(),
        (Choice::Deny, _) => "Denied.".into(),
        (Choice::AllowAlways, _) if label.is_empty() => "Always allowed.".into(),
        (Choice::AllowAlways, Some(path)) => format!("Always allowing {label}; saved to {path}."),
        (Choice::AllowAlways, None) => {
            format!("Always allowing {label} for this session; not saved.")
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Question,
    Duplicate,
    Interrupted,
    Invalid,
    Malformed,
    NoGate,
    NotListening,
    NoClient,
    ListenerStopped,
    Unavailable,
}

impl Refusal {
    pub fn response(self, id: &str) -> String {
        let message = match self {
            Self::Question => "ralph chat cannot return answers through this form. Ask the question in your reply text instead.",
            Self::Duplicate => "Ralph refused this tool call because it received a duplicate request ID.",
            Self::Interrupted => "Ralph refused this tool call because the turn was interrupted.",
            Self::Invalid => "Ralph refused this tool call because the request has invalid permission flags.",
            Self::Malformed => "Ralph refused this tool call because the permission request is malformed.",
            Self::NoGate => "Ralph refused this tool call because there is no gate to request approval.",
            Self::NotListening => "Ralph refused this tool call because the permission gate is not listening for requests.",
            Self::NoClient => "Ralph refused this tool call because no client received the approval request.",
            Self::ListenerStopped => "Ralph refused this tool call because the permission listener stopped.",
            Self::Unavailable => "Ralph refused this tool call because it could not create an approval token.",
        };
        super::claude::control_response(id, &json!({"behavior": "deny", "message": message}))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum GateCall {
    Allow,
    Deny,
    Prompt(Classes),
    Other,
}

pub fn mcptools_gate(grants: Grants, ask: &ClaudePermission) -> GateCall {
    match mcptools_decision(ask) {
        McptoolsDecision::Other => GateCall::Other,
        McptoolsDecision::Deny => GateCall::Deny,
        McptoolsDecision::Read => GateCall::Allow,
        McptoolsDecision::Elevated(needed) => match grants.missing(needed) {
            missing if missing == Classes::default() => GateCall::Allow,
            missing => GateCall::Prompt(missing),
        },
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ChatApproval {
    Allow,
    Ask(Option<Classes>),
    Refuse(Refusal),
}

pub fn chat_approval(mode: PermissionMode, grants: Grants, ask: &ClaudePermission) -> ChatApproval {
    match ask.content.tool.as_str() {
        "ExitPlanMode" => ChatApproval::Ask(None),
        "AskUserQuestion" => ChatApproval::Refuse(Refusal::Question),
        _ => match (mcptools_gate(grants, ask), mode) {
            (GateCall::Allow, _) | (GateCall::Other, PermissionMode::Yolo) => ChatApproval::Allow,
            (GateCall::Deny, _) => ChatApproval::Refuse(Refusal::Invalid),
            (GateCall::Prompt(classes), _) => ChatApproval::Ask(Some(classes)),
            (GateCall::Other, PermissionMode::Ask) => ChatApproval::Ask(None),
        },
    }
}

pub fn auto_answer(mode: PermissionMode, grants: Grants, ask: &ClaudePermission) -> Option<String> {
    let id = &ask.content.request_id;
    let allow = || Some(permission_response(id, ALLOW_ONCE, &ask.input));
    match (mcptools_gate(grants, ask), mode) {
        (GateCall::Allow, _) | (GateCall::Prompt(_) | GateCall::Other, PermissionMode::Yolo) => {
            allow()
        }
        (GateCall::Deny, _) => Some(deny_line(id)),
        (GateCall::Prompt(_) | GateCall::Other, PermissionMode::Ask) => None,
    }
}

pub fn blocked_notice(
    thread: Option<&str>,
    worker: &str,
    content: Option<&BlockedContent>,
) -> String {
    let label = thread.map_or_else(|| worker.to_string(), |name| format!("{name}/{worker}"));
    match content {
        Some(content) => permission_card(
            content,
            &CardContext {
                thread,
                worker,
                missing: Classes::default(),
                show_fallback: worker == crate::chat_answer::CHAT_TARGET,
            },
        )
        .plain(),
        None => format!("{label} permission settled"),
    }
}

#[derive(Deserialize)]
struct PublishedRequest {
    #[serde(default)]
    request_id: String,
    #[serde(default)]
    pending: Vec<String>,
}

pub fn pending_requests(marker: &str) -> Vec<String> {
    match serde_json::from_str::<PublishedRequest>(marker) {
        Ok(published) if !published.pending.is_empty() => published.pending,
        Ok(published) if !published.request_id.is_empty() => vec![published.request_id],
        _ => Vec::new(),
    }
}

pub fn oldest_worker_answer<'a>(
    workers: &[WorkerState],
    blocked: impl IntoIterator<Item = (&'a str, u128, &'a str)>,
    choice: Choice,
) -> Option<AnswerArgs> {
    let actionable = actionable_ids(workers);
    let (worker, _, marker) = blocked
        .into_iter()
        .filter(|(worker, ..)| actionable.iter().any(|id| id == worker))
        .min_by_key(|(_, since, _)| *since)?;
    let content = serde_json::from_str::<BlockedContent>(marker).ok()?;
    let option = choice.option_id();
    let request = pending_requests(marker).into_iter().next()?;
    content
        .options
        .iter()
        .any(|offered| offered.option_id == option)
        .then(|| AnswerArgs {
            worker: worker.to_string(),
            request,
            option: option.to_string(),
        })
}

impl BlockedContent {
    pub fn render(&self) -> String {
        json!(self).to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionMode {
    #[default]
    Ask,
    Yolo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionAnswer {
    pub request_id: String,
    pub option_id: String,
}

impl PermissionAnswer {
    pub fn decode(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| format!("unreadable permission answer: {e}"))
    }
}

pub fn process_request_id(process: &str, raw: &str) -> String {
    format!("{process}.{raw}")
}

pub fn pending_position<'a>(
    pending: impl Iterator<Item = &'a str>,
    request_id: &str,
) -> Result<usize, String> {
    let request_id = request_id.trim();
    let ids: Vec<&str> = pending.collect();
    ids.iter()
        .position(|id| !request_id.is_empty() && *id == request_id)
        .ok_or_else(|| {
            let listed = if ids.is_empty() {
                "none".to_string()
            } else {
                ids.join(", ")
            };
            if request_id.is_empty() {
                format!(
                    "this worker is waiting on a permission request; pass request. pending: {listed}"
                )
            } else {
                format!("stale request {request_id}; pending: {listed}")
            }
        })
}

pub fn match_option<'a>(
    options: &'a [PermissionOption],
    text: &str,
) -> Option<&'a PermissionOption> {
    let text = text.trim();
    options.iter().find(|option| option.option_id == text)
}

pub fn no_option_message(options: &[PermissionOption]) -> String {
    let ids: Vec<&str> = options
        .iter()
        .map(|option| option.option_id.as_str())
        .collect();
    format!(
        "No permission option matches that answer. Valid optionIds: {}.",
        ids.join(", ")
    )
}

pub fn permission_alert_report(
    id: &WorkerId,
    at: DateTime<Utc>,
    content: &BlockedContent,
) -> Report {
    let ids: Vec<&str> = content
        .options
        .iter()
        .map(|option| option.option_id.as_str())
        .collect();
    Report::ralph_blocked(
        id,
        at,
        format!(
            "Worker {} is waiting for a permission answer on {}: {}. Answer it with reply, request {} and one optionId: {}.",
            id.as_str(),
            content.tool,
            content.summary,
            content.request_id,
            ids.join(", ")
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_status::WorkerActivity;
    use crate::workers_view::RowState;

    fn ask(tool: &str, input: serde_json::Value) -> ClaudePermission {
        ClaudePermission {
            input,
            content: BlockedContent {
                request_id: "r".into(),
                tool: tool.into(),
                summary: String::new(),
                options: Vec::new(),
                pending: Vec::new(),
            },
        }
    }

    #[test]
    fn mcptools_decisions_fail_closed() {
        use McptoolsDecision::*;
        for (tool, input, want) in [
            ("mcp__mcptools__execute", json!({"code": "read"}), Read),
            (
                "mcp__mcptools__call_tool",
                json!({"allowWrites": false, "allowSpend": false}),
                Read,
            ),
            (
                "mcp__mcptools__execute",
                json!({"allowWrites": true}),
                Elevated(Classes {
                    writes: true,
                    spend: false,
                }),
            ),
            (
                "mcp__mcptools__call_tool",
                json!({"allowSpend": true}),
                Elevated(Classes {
                    writes: false,
                    spend: true,
                }),
            ),
            ("mcp__mcptools__execute", json!({"allowSpend": null}), Deny),
            (
                "mcp__mcptools__call_tool",
                json!({"allowWrites": "false"}),
                Deny,
            ),
            ("mcp__mcptools__find_tools", json!({}), Other),
            ("Bash", json!({}), Other),
        ] {
            assert_eq!(
                mcptools_decision(&ask(tool, input.clone())),
                want,
                "{tool} {input}"
            );
        }
    }

    fn gate(grants: Grants, tool: &str, input: serde_json::Value) -> GateCall {
        mcptools_gate(grants, &ask(tool, input))
    }

    const WRITES: Grants = Grants {
        writes: true,
        spend: false,
    };
    const SPEND: Grants = Grants {
        writes: false,
        spend: true,
    };
    const BOTH: Grants = Grants {
        writes: true,
        spend: true,
    };

    #[test]
    fn gate_prompts_for_each_ungranted_class() {
        let none = Grants::default();
        let execute = "mcp__mcptools__execute";
        assert_eq!(
            gate(none, execute, json!({"allowWrites": true})),
            GateCall::Prompt(Classes {
                writes: true,
                spend: false
            })
        );
        assert_eq!(
            gate(none, execute, json!({"allowSpend": true})),
            GateCall::Prompt(Classes {
                writes: false,
                spend: true
            })
        );
        assert_eq!(
            gate(
                none,
                execute,
                json!({"allowWrites": true, "allowSpend": true})
            ),
            GateCall::Prompt(Classes {
                writes: true,
                spend: true
            })
        );
    }

    #[test]
    fn gate_allows_only_when_every_needed_class_is_granted() {
        let call = "mcp__mcptools__call_tool";
        let both = json!({"allowWrites": true, "allowSpend": true});
        assert_eq!(
            gate(WRITES, call, json!({"allowWrites": true})),
            GateCall::Allow
        );
        assert_eq!(
            gate(SPEND, call, json!({"allowSpend": true})),
            GateCall::Allow
        );
        assert_eq!(gate(BOTH, call, both.clone()), GateCall::Allow);
        assert_eq!(
            gate(WRITES, call, both),
            GateCall::Prompt(Classes {
                writes: false,
                spend: true
            })
        );
        assert_eq!(
            gate(SPEND, call, json!({"allowWrites": true})),
            GateCall::Prompt(Classes {
                writes: true,
                spend: false
            })
        );
    }

    #[test]
    fn gate_allows_reads_denies_malformed_and_skips_other_tools() {
        let execute = "mcp__mcptools__execute";
        for grants in [Grants::default(), BOTH] {
            assert_eq!(
                gate(grants, execute, json!({"code": "read"})),
                GateCall::Allow
            );
            assert_eq!(
                gate(grants, execute, json!({"allowWrites": "true"})),
                GateCall::Deny
            );
            assert_eq!(
                gate(grants, execute, json!({"allowSpend": null})),
                GateCall::Deny
            );
            assert_eq!(gate(grants, "Bash", json!({})), GateCall::Other);
        }
    }

    #[test]
    fn bash_mcptools_commands_are_classified_by_segment() {
        use McptoolsDecision::*;
        let writes = || {
            Elevated(Classes {
                writes: true,
                spend: false,
            })
        };
        let spend = || {
            Elevated(Classes {
                writes: false,
                spend: true,
            })
        };
        let both = || {
            Elevated(Classes {
                writes: true,
                spend: true,
            })
        };
        for (command, want) in [
            ("mcptools linear issue update X", writes()),
            ("FOO=1 mcptools images generate", spend()),
            ("env A=1 mcptools images generate", spend()),
            ("cd x && mcptools linear issue get", writes()),
            (
                "mcptools images generate | cat; mcptools linear issue get",
                both(),
            ),
            ("mcptools-x run", Other),
            ("echo mcptools", Other),
            ("/usr/bin/mcptools linear", Other),
            ("", Other),
        ] {
            assert_eq!(
                mcptools_decision(&ask("Bash", json!({ "command": command }))),
                want,
                "{command}"
            );
        }
        assert_eq!(
            mcptools_decision(&ask("Bash", json!({ "command": 7 }))),
            Other
        );
    }

    #[test]
    fn yolo_grants_both_classes_and_ask_grants_none() {
        assert_eq!(Grants::for_mode(PermissionMode::Yolo), BOTH);
        assert_eq!(Grants::for_mode(PermissionMode::Ask), Grants::default());
        assert_eq!(WRITES.union(SPEND), BOTH);
    }

    #[test]
    fn grants_parse_missing_valid_and_invalid() {
        assert_eq!(parse_grants(None), (Grants::default(), None));
        assert_eq!(
            parse_grants(Some("{\"writes\":true,\"spend\":false}")),
            (WRITES, None)
        );
        assert_eq!(parse_grants(Some("{\"spend\":true}")), (SPEND, None));
        let (grants, warning) = parse_grants(Some("not json"));
        assert_eq!(grants, Grants::default());
        assert!(warning.is_some());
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
    fn match_option_takes_only_an_exact_option_id() {
        let options = options();
        assert_eq!(match_option(&options, "allow-once"), Some(&options[0]));
        assert_eq!(match_option(&options, " reject-once\n"), Some(&options[1]));
        assert_eq!(match_option(&options, &options[0].name), None);
        assert_eq!(match_option(&options, "Allow-Once"), None);
        assert_eq!(match_option(&options, "yes"), None);
        assert_eq!(match_option(&options, ""), None);
    }

    #[test]
    fn the_permission_alert_names_the_tool_and_every_option() {
        let content = BlockedContent {
            request_id: "7".into(),
            tool: "shell".into(),
            summary: "ls".into(),
            options: options(),
            pending: Vec::new(),
        };
        let report = permission_alert_report(
            &WorkerId::parse("A").unwrap(),
            chrono::DateTime::UNIX_EPOCH,
            &content,
        );
        assert!(report.text.contains("shell"));
        assert!(report.text.contains("request 7"));
        assert!(report.text.contains("allow-once, reject-once"));
    }

    #[test]
    fn pending_requests_keep_queue_order_and_fall_back_to_the_front() {
        assert_eq!(
            pending_requests(r#"{"request_id":"b","pending":["b","a"]}"#),
            ["b", "a"]
        );
        assert_eq!(pending_requests(r#"{"request_id":"b","tool":"t"}"#), ["b"]);
        assert!(pending_requests("").is_empty());
    }

    #[test]
    fn an_answer_without_a_request_id_lists_every_pending_id() {
        assert_eq!(
            pending_position(["a", "b"].into_iter(), " "),
            Err(
                "this worker is waiting on a permission request; pass request. pending: a, b"
                    .into()
            )
        );
    }

    #[test]
    fn a_request_id_carries_its_host_process_before_the_raw_id() {
        assert_eq!(process_request_id("12-34", "0"), "12-34.0");
        assert_ne!(process_request_id("a", "0"), process_request_id("b", "0"));
    }

    #[test]
    fn no_option_message_lists_every_option_id() {
        let message = no_option_message(&options());
        assert!(message.contains("allow-once, reject-once"));
    }

    #[test]
    fn keys_y_n_a_pick_a_choice_and_anything_else_is_not_an_answer() {
        for (line, want) in [
            ("y", Some(Choice::AllowOnce)),
            (" y ", Some(Choice::AllowOnce)),
            ("Y", Some(Choice::AllowOnce)),
            ("n", Some(Choice::Deny)),
            ("A", Some(Choice::AllowAlways)),
            ("yes", None),
            ("", None),
            ("y please", None),
        ] {
            assert_eq!(Choice::from_key(line), want, "{line:?}");
        }
    }

    #[test]
    fn option_ids_round_trip_through_choice() {
        for choice in [Choice::AllowOnce, Choice::Deny, Choice::AllowAlways] {
            assert_eq!(Choice::from_option(choice.option_id()), Some(choice));
        }
        assert_eq!(Choice::from_option("once"), None);
    }

    #[test]
    fn saved_grants_merge_with_the_new_classes() {
        let writes = Classes {
            writes: true,
            spend: false,
        };
        let spend = Classes {
            writes: false,
            spend: true,
        };
        let merged = |text: Option<&str>, added| {
            let (json, _) = merged_grants(text, added);
            parse_grants(Some(&json)).0
        };
        assert_eq!(merged(None, writes), WRITES);
        assert_eq!(merged(Some(r#"{"writes":true}"#), spend), BOTH);
        assert_eq!(merged(Some(r#"{"spend":true}"#), spend), SPEND);
        let (json, warning) = merged_grants(Some("not json"), writes);
        assert_eq!(parse_grants(Some(&json)).0, WRITES);
        assert!(warning.is_some());
    }

    #[test]
    fn answer_messages_say_what_happened() {
        let both = Classes {
            writes: true,
            spend: true,
        };
        assert_eq!(
            answer_message(Choice::AllowOnce, both, None),
            "Allowed once."
        );
        assert_eq!(answer_message(Choice::Deny, both, None), "Denied.");
        assert_eq!(
            answer_message(Choice::AllowAlways, both, Some("/s/g.json")),
            "Always allowing writes and spend; saved to /s/g.json."
        );
        assert!(answer_message(Choice::AllowAlways, both, None).contains("not saved"));
    }

    #[test]
    fn blocked_notice_prints_the_tool_once_when_the_summary_is_the_tool() {
        let content = |summary: &str| BlockedContent {
            request_id: "r".into(),
            tool: "mcp__mcptools__execute".into(),
            summary: summary.into(),
            options: Vec::new(),
            pending: Vec::new(),
        };
        assert_eq!(
            blocked_notice(None, "w", Some(&content("mcp__mcptools__execute"))),
            "\u{2502} Permission (w \u{b7} mcp__mcptools__execute)\n\u{2502}   /answer w r"
        );
        assert_eq!(
            blocked_notice(None, "w", Some(&content("ls"))),
            "\u{2502} Permission (w \u{b7} mcp__mcptools__execute): ls\n\u{2502}   /answer w r"
        );
    }

    #[test]
    fn only_elevated_mcptools_asks_offer_allow_always_and_it_allows() {
        let ids = |tool: &str, input: serde_json::Value| -> Vec<String> {
            offer_allow_always(ask(tool, input))
                .content
                .options
                .iter()
                .map(|option| option.option_id.clone())
                .collect()
        };
        assert_eq!(
            ids(
                "mcp__mcptools__execute",
                serde_json::json!({"allowWrites": true})
            ),
            ["allow_always"]
        );
        assert!(ids("Bash", serde_json::json!({"allowWrites": true})).is_empty());
        let allow: serde_json::Value = serde_json::from_str(&crate::worker::permission_response(
            "r1",
            ALLOW_ALWAYS,
            &serde_json::json!({}),
        ))
        .unwrap();
        assert_eq!(allow["response"]["response"]["behavior"], "allow");
    }
    fn behavior(line: Option<String>) -> Option<String> {
        let answer: serde_json::Value = serde_json::from_str(&line?).unwrap();
        answer["response"]["response"]["behavior"]
            .as_str()
            .map(str::to_string)
    }

    #[test]
    fn ask_mode_allows_elevated_asks_whose_classes_are_all_granted() {
        let writes = ask("mcp__mcptools__execute", json!({"allowWrites": true}));
        let both = ask(
            "mcp__mcptools__execute",
            json!({"allowWrites": true, "allowSpend": true}),
        );
        let bash = ask("Bash", json!({"command": "mcptools linear issue update X"}));
        let mode = PermissionMode::Ask;
        assert_eq!(
            behavior(auto_answer(mode, WRITES, &writes)).as_deref(),
            Some("allow")
        );
        assert_eq!(
            behavior(auto_answer(mode, WRITES, &bash)).as_deref(),
            Some("allow")
        );
        assert_eq!(auto_answer(mode, WRITES, &both), None);
        assert_eq!(auto_answer(mode, Grants::default(), &writes), None);
        assert_eq!(auto_answer(mode, SPEND, &writes), None);
    }
    fn marker(request: &str, pending: &[&str], options: &[&str]) -> String {
        BlockedContent {
            request_id: request.into(),
            tool: "Bash".into(),
            summary: String::new(),
            options: options
                .iter()
                .map(|id| PermissionOption {
                    option_id: (*id).into(),
                    name: String::new(),
                    kind: String::new(),
                })
                .collect(),
            pending: pending.iter().map(|id| (*id).into()).collect(),
        }
        .render()
    }

    #[test]
    fn a_bare_key_answers_the_front_request_of_the_oldest_blocked_worker() {
        let old = marker(
            "p.2",
            &["p.2", "p.3"],
            &["allow_once", "deny", "allow_always"],
        );
        let new = marker("p.9", &[], &["allow_once", "deny"]);
        let blocked = [("b", 20, new.as_str()), ("a", 10, old.as_str())];
        let workers = [present("a"), present("b")];
        let answer = oldest_worker_answer(&workers, blocked, Choice::AllowAlways).unwrap();
        assert_eq!(
            (
                answer.worker.as_str(),
                answer.request.as_str(),
                answer.option.as_str()
            ),
            ("a", "p.2", "allow_always")
        );
        assert_eq!(
            oldest_worker_answer(&workers, [("a", 1, new.as_str())], Choice::AllowAlways),
            None
        );
        assert_eq!(
            oldest_worker_answer(&workers, [("a", 1, "not json")], Choice::Deny),
            None
        );
        assert_eq!(oldest_worker_answer(&workers, [], Choice::Deny), None);
        let cursor = marker("p.1", &[], &["allow_once", "reject_once"]);
        assert_eq!(
            oldest_worker_answer(&workers, [("a", 1, cursor.as_str())], Choice::Deny),
            None
        );
    }

    fn present(id: &str) -> WorkerState {
        WorkerState {
            id: id.into(),
            state: RowState::Live(WorkerActivity::Permission),
        }
    }

    #[test]
    fn a_bare_key_skips_gone_and_unparsed_workers() {
        let asked = marker("p.1", &[], &["allow_once"]);
        let gone = WorkerState {
            state: RowState::Gone,
            ..present("gone")
        };
        let workers = [gone, present("bad_id"), present("live")];
        let blocked = [
            ("gone", 1, asked.as_str()),
            ("bad_id", 2, asked.as_str()),
            ("live", 3, asked.as_str()),
        ];
        let answer = oldest_worker_answer(&workers, blocked, Choice::AllowOnce);
        assert_eq!(answer.map(|answer| answer.worker), Some("live".into()));
        assert_eq!(
            oldest_worker_answer(&workers[..2], blocked, Choice::AllowOnce),
            None
        );
    }
}
