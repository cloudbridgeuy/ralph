use super::{
    opencode_blocked_content, permission_decision, OpencodeModel, PermissionAsked,
    PermissionDecision,
};
use crate::chat::MCPTOOLS_SERVER;
use crate::worker::{
    close_handoff, match_option, no_option_message, pending_position, ExitMark, Handoff, MarkWrite,
    Notice, QueuedFacts, QueuedOwner, QueuedWorker, Scope, GUARDED_COMMANDS, GUARDED_PROGRAMS,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const OPENCODE_SPAWN_DIR: &str = "opencode-spawn";
pub const OPENCODE_PREFLIGHT_DIR: &str = "opencode-preflight";
pub const OPENCODE_HEALTHY_DIR: &str = "opencode-healthy";
pub const OPENCODE_CLOSE_DIR: &str = "opencode-close";
pub const OPENCODE_ERROR_DIR: &str = "opencode-error";
pub const OPENCODE_OWNER_DIR: &str = "opencode-owner";
pub const OPENCODE_ANSWER_DIR: &str = "opencode-answer";
pub const OPENCODE_PROMPT_DIR: &str = "opencode-prompt";
pub const OPENCODE_INTERRUPT_DIR: &str = "opencode-interrupt";
pub const OPENCODE_INTERRUPT_RESULT_DIR: &str = "opencode-interrupt-result";
const MCPTOOLS_ESCAPE_TOOLS: [&str; 2] = ["execute", "call_tool"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionRules {
    Attended,
    Unattended,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpencodeSpawn {
    pub worktree: PathBuf,
    pub inbox: PathBuf,
    pub model: OpencodeModel,
    pub task: String,
    pub at: u64,
    pub snapshots: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scheduled: bool,
}

impl OpencodeSpawn {
    pub fn parse(text: &str) -> Option<Self> {
        serde_json::from_str(text).ok()
    }

    pub fn render(&self) -> String {
        json!(self).to_string()
    }

    pub fn session_rules(&self) -> SessionRules {
        if self.scheduled {
            SessionRules::Unattended
        } else {
            SessionRules::Attended
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerRecord {
    pub port: u16,
    pub password: String,
    pub pid: u32,
    pub start: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_start: Option<String>,
}

impl ServerRecord {
    pub fn parse(text: &str) -> Option<Self> {
        serde_json::from_str(text).ok()
    }

    pub fn render(&self) -> String {
        json!(self).to_string()
    }
}

pub fn opencode_server_record_path(tmp: &Path, pid: u32) -> PathBuf {
    tmp.join(format!("ralph-opencode-{pid}.json"))
}

const SERVER_RECORD_PREFIX: &str = "ralph-opencode-";
const SERVER_RECORD_SUFFIX: &str = ".json";

pub fn server_record_pid(file_name: &str) -> Option<u32> {
    file_name
        .strip_prefix(SERVER_RECORD_PREFIX)?
        .strip_suffix(SERVER_RECORD_SUFFIX)?
        .parse()
        .ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerRecordFacts<'a> {
    pub file_pid: Option<u32>,
    pub own_pid: u32,
    pub record: Option<&'a ServerRecord>,
    pub file_pid_start_now: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordFate {
    Keep,
    Delete,
    Ignore,
}

pub fn server_record_fate(facts: ServerRecordFacts) -> RecordFate {
    let Some(file_pid) = facts.file_pid else {
        return RecordFate::Ignore;
    };
    if file_pid == facts.own_pid {
        return RecordFate::Keep;
    }
    let Some(start_now) = facts.file_pid_start_now else {
        return RecordFate::Delete;
    };
    match facts.record {
        Some(record) if record.pid == file_pid && record.start == start_now => RecordFate::Keep,
        Some(_) => RecordFate::Delete,
        None => RecordFate::Keep,
    }
}

pub fn server_record_usable(
    record: &ServerRecord,
    own_pid: u32,
    own_start_now: Option<&str>,
) -> bool {
    record.pid == own_pid && own_start_now == Some(record.start.as_str())
}

pub fn stale_server_group(record: &ServerRecord, server_start_now: Option<&str>) -> Option<u32> {
    let pid = record.server_pid?;
    let start = record.server_start.as_deref()?;
    (server_start_now == Some(start)).then_some(pid)
}

pub fn session_permissions(rules: SessionRules) -> Value {
    let mut permissions = vec![rule("*", "*", "allow"), rule("question", "*", "deny")];
    if rules == SessionRules::Unattended {
        permissions.extend(unattended_asks());
    }
    Value::Array(permissions)
}

fn rule(action: &str, resource: &str, effect: &str) -> Value {
    json!({ "action": action, "resource": resource, "effect": effect })
}

fn unattended_asks() -> impl Iterator<Item = Value> {
    let commands = GUARDED_COMMANDS.map(|[program, command]| format!("{program} {command} *"));
    let programs = GUARDED_PROGRAMS.map(|program| format!("{program} *"));
    let shell = commands
        .into_iter()
        .chain(programs)
        .map(|command| rule("shell", &command, "ask"));
    let mcptools = MCPTOOLS_ESCAPE_TOOLS.map(|tool| format!("{MCPTOOLS_SERVER}_{tool}"));
    ["external_directory", "subagent"]
        .map(String::from)
        .into_iter()
        .chain(mcptools)
        .map(|action| rule(&action, "*", "ask"))
        .chain(shell)
}

pub fn permission_reply_path(session_id: &str, request_id: &str) -> String {
    format!("/api/session/{session_id}/permission/{request_id}/reply")
}

pub fn answer_decision(
    pending: &[PermissionAsked],
    request_id: &str,
    text: &str,
) -> Result<(String, PermissionDecision), String> {
    let asked =
        &pending[pending_position(pending.iter().map(|asked| asked.id.as_str()), request_id)?];
    let options = opencode_blocked_content(asked).options;
    let option = match_option(&options, text).ok_or_else(|| no_option_message(&options))?;
    let decision =
        permission_decision(&option.option_id).ok_or_else(|| no_option_message(&options))?;
    Ok((asked.id.clone(), decision))
}

pub fn opencode_close_handoff(
    owner_exists: bool,
    session_exists: bool,
    elapsed: Duration,
) -> Handoff {
    close_handoff(owner_exists || session_exists, elapsed)
}

pub fn orphan_owners<'a>(owners: &'a [String], loaded: &[&str]) -> Vec<&'a str> {
    owners
        .iter()
        .map(String::as_str)
        .filter(|owner| !loaded.contains(owner))
        .collect()
}

pub fn orphan_mark(existing: Option<&ExitMark>) -> MarkWrite {
    match existing {
        Some(mark) if mark.notice == Notice::Posted => MarkWrite::Keep,
        _ => MarkWrite::Write(ExitMark {
            scope: Scope::Worker,
            reason: "the chat that ran this opencode worker ended".to_string(),
            notice: Notice::Pending,
        }),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpencodeSessionFacts {
    pub verified: bool,
    pub server_up: bool,
    pub exit: Option<Scope>,
}

pub fn opencode_queued_facts(session: Option<OpencodeSessionFacts>) -> QueuedFacts {
    let (worker, starting) = match session {
        None => (QueuedWorker::Absent, false),
        Some(facts) if facts.verified || facts.server_up => (QueuedWorker::Alive, false),
        Some(facts) if facts.exit.as_ref().is_some_and(Scope::ends_worker) => {
            (QueuedWorker::Exited, false)
        }
        Some(_) => (QueuedWorker::Absent, true),
    };
    QueuedFacts {
        worker,
        starting,
        owner: QueuedOwner::Missing,
    }
}

pub fn session_missing(message: &str) -> bool {
    message.contains("HTTP 404")
}

pub fn transient_request_error(message: &str) -> bool {
    message
        .strip_prefix("HTTP ")
        .and_then(|rest| rest.get(..3))
        .and_then(|code| code.parse::<u16>().ok())
        .is_some_and(|status| matches!(status, 404 | 408 | 429 | 500..=599))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::{queued_disposition, Queued};

    #[test]
    fn an_orphan_mark_keeps_a_posted_mark() {
        let MarkWrite::Write(first) = orphan_mark(None) else {
            panic!("an orphan with no mark gets one");
        };
        assert_eq!(first.notice, Notice::Pending);
        let posted = ExitMark {
            notice: Notice::Posted,
            ..first.clone()
        };
        assert_eq!(orphan_mark(Some(&posted)), MarkWrite::Keep);
        assert_eq!(orphan_mark(Some(&first)), MarkWrite::Write(first.clone()));
    }

    #[test]
    fn only_owners_without_a_loaded_session_are_orphans() {
        let owners = ["A".to_string(), "B".to_string()];
        assert_eq!(orphan_owners(&owners, &["B"]), ["A"]);
    }

    #[test]
    fn an_unverified_session_holds_its_queue_until_a_server_or_an_exit() {
        let queued = |server_up, exit| {
            queued_disposition(&opencode_queued_facts(Some(OpencodeSessionFacts {
                verified: false,
                server_up,
                exit,
            })))
        };
        assert_eq!(queued(false, None), Queued::Hold);
        assert_eq!(
            queued(false, Some(Scope::Server("pid 7".into()))),
            Queued::Hold
        );
        assert_eq!(queued(false, Some(Scope::Worker)), Queued::Lost);
        assert_eq!(queued(true, None), Queued::Deliver);
    }

    #[test]
    fn spawn_request_round_trips_and_rejects_garbage() {
        let request = OpencodeSpawn {
            worktree: PathBuf::from("/w"),
            inbox: PathBuf::from("/i"),
            model: "github-copilot/claude-haiku-4.5".parse().unwrap(),
            task: "do \"it\"\nnow".to_string(),
            at: 7,
            snapshots: true,
            scheduled: true,
        };
        assert_eq!(OpencodeSpawn::parse(&request.render()), Some(request));
        assert_eq!(OpencodeSpawn::parse("nope"), None);
    }

    #[test]
    fn spawn_request_round_trip_keeps_the_model_text() {
        let bare =
            r#"{"worktree":"/w","inbox":"/i","model":"a/m","task":"t","at":7,"snapshots":false}"#;
        let rendered = OpencodeSpawn::parse(bare).unwrap().render();
        assert!(rendered.contains(r#""model":"a/m""#), "{rendered}");
    }

    #[test]
    fn a_spawn_request_with_a_bad_model_does_not_parse() {
        let bare =
            r#"{"worktree":"/w","inbox":"/i","model":"m","task":"t","at":7,"snapshots":false}"#;
        assert_eq!(OpencodeSpawn::parse(bare), None);
    }

    #[test]
    fn spawn_request_without_scheduled_parses_as_unscheduled() {
        let bare =
            r#"{"worktree":"/w","inbox":"/i","model":"a/m","task":"t","at":7,"snapshots":false}"#;
        let request = OpencodeSpawn::parse(bare).unwrap();
        assert!(!request.scheduled);
        assert!(!request.render().contains("scheduled"));
    }

    #[test]
    fn server_record_round_trips_and_rejects_garbage() {
        let record = record(7, "Mon Jan  1 00:00:00 2026");
        assert_eq!(ServerRecord::parse(&record.render()), Some(record));
        assert_eq!(ServerRecord::parse(""), None);
    }

    #[test]
    fn server_record_without_owner_fields_fails_to_parse() {
        assert_eq!(
            ServerRecord::parse(r#"{"port":4096,"password":"abc"}"#),
            None
        );
    }

    fn record(pid: u32, start: &str) -> ServerRecord {
        ServerRecord {
            port: 4096,
            password: "abc".to_string(),
            pid,
            start: start.to_string(),
            server_pid: None,
            server_start: None,
        }
    }

    fn with_server(pid: u32, start: &str) -> ServerRecord {
        ServerRecord {
            server_pid: Some(pid),
            server_start: Some(start.to_string()),
            ..record(1, "s")
        }
    }

    #[test]
    fn stale_group_needs_matching_server_start() {
        let rec = with_server(77, "t");
        assert_eq!(stale_server_group(&rec, Some("t")), Some(77));
        assert_eq!(stale_server_group(&rec, Some("u")), None);
        assert_eq!(stale_server_group(&rec, None), None);
        assert_eq!(stale_server_group(&record(1, "s"), Some("t")), None);
    }

    #[test]
    fn old_record_without_server_fields_parses() {
        let text = r#"{"port":1,"password":"p","pid":2,"start":"s"}"#;
        let rec = ServerRecord::parse(text).unwrap();
        assert_eq!((rec.server_pid, rec.server_start), (None, None));
    }

    fn fate(
        file_pid: Option<u32>,
        record: Option<&ServerRecord>,
        start_now: Option<&str>,
    ) -> RecordFate {
        server_record_fate(ServerRecordFacts {
            file_pid,
            own_pid: 1,
            record,
            file_pid_start_now: start_now,
        })
    }

    #[test]
    fn server_record_pid_is_strict() {
        assert_eq!(server_record_pid("ralph-opencode-42.json"), Some(42));
        assert_eq!(server_record_pid("ralph-opencode-x.json"), None);
        assert_eq!(server_record_pid("ralph-opencode-1.txt"), None);
        assert_eq!(server_record_pid("ralph-opencode-.json"), None);
        assert_eq!(server_record_pid("other.json"), None);
    }

    #[test]
    fn fate_ignores_malformed_names() {
        assert_eq!(fate(None, None, None), RecordFate::Ignore);
    }

    #[test]
    fn fate_keeps_own_record() {
        assert_eq!(fate(Some(1), None, None), RecordFate::Keep);
    }

    #[test]
    fn fate_keeps_record_of_live_owner() {
        let rec = record(5, "s");
        assert_eq!(fate(Some(5), Some(&rec), Some("s")), RecordFate::Keep);
    }

    #[test]
    fn fate_deletes_record_of_dead_owner() {
        let rec = record(5, "s");
        assert_eq!(fate(Some(5), Some(&rec), None), RecordFate::Delete);
        assert_eq!(fate(Some(5), None, None), RecordFate::Delete);
    }

    #[test]
    fn fate_deletes_record_of_reused_pid() {
        let rec = record(5, "old");
        assert_eq!(fate(Some(5), Some(&rec), Some("new")), RecordFate::Delete);
        let other = record(6, "new");
        assert_eq!(fate(Some(5), Some(&other), Some("new")), RecordFate::Delete);
    }

    #[test]
    fn fate_keeps_unreadable_record_of_live_pid() {
        assert_eq!(fate(Some(5), None, Some("s")), RecordFate::Keep);
    }

    #[test]
    fn usable_needs_matching_pid_and_start() {
        let rec = record(9, "s");
        assert!(server_record_usable(&rec, 9, Some("s")));
        assert!(!server_record_usable(&rec, 8, Some("s")));
        assert!(!server_record_usable(&rec, 9, Some("t")));
        assert!(!server_record_usable(&rec, 9, None));
    }

    #[test]
    fn server_record_path_is_keyed_by_the_chat_pid() {
        assert_eq!(
            opencode_server_record_path(Path::new("/tmp"), 42),
            PathBuf::from("/tmp/ralph-opencode-42.json")
        );
    }

    #[test]
    fn permissions_allow_everything_then_deny_questions_last() {
        let rules = session_permissions(SessionRules::Attended);
        let rules = rules.as_array().unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0]["action"], "*");
        assert_eq!(rules[0]["effect"], "allow");
        assert_eq!(rules[1]["action"], "question");
        assert_eq!(rules[1]["effect"], "deny");
    }

    fn glob(pattern: &str, text: &str) -> bool {
        if pattern.strip_suffix(" *") == Some(text) {
            return true;
        }
        let parts: Vec<&str> = pattern.split('*').collect();
        let [first, middle @ .., last] = parts.as_slice() else {
            return pattern == text;
        };
        let Some(mut rest) = text.strip_prefix(first) else {
            return false;
        };
        for part in middle {
            let Some(at) = rest.find(part) else {
                return false;
            };
            rest = &rest[at + part.len()..];
        }
        rest.ends_with(last)
    }

    fn effect(rules: SessionRules, action: &str, resource: &str) -> String {
        let rules = session_permissions(rules);
        rules
            .as_array()
            .unwrap()
            .iter()
            .rfind(|rule| {
                glob(rule["action"].as_str().unwrap(), action)
                    && glob(rule["resource"].as_str().unwrap(), resource)
            })
            .map_or("ask", |rule| rule["effect"].as_str().unwrap())
            .to_string()
    }

    #[test]
    fn unattended_session_asks_before_leaving_the_worktree() {
        assert_eq!(
            effect(SessionRules::Unattended, "external_directory", "/tmp/x"),
            "ask"
        );
    }

    #[test]
    fn unattended_session_asks_before_guarded_commands() {
        for [program, command] in GUARDED_COMMANDS {
            let bare = format!("{program} {command}");
            let full = format!("{program} {command} origin main");
            assert_eq!(
                effect(SessionRules::Unattended, "shell", &bare),
                "ask",
                "{bare}"
            );
            assert_eq!(
                effect(SessionRules::Unattended, "shell", &full),
                "ask",
                "{full}"
            );
        }
    }

    #[test]
    fn unattended_session_asks_before_the_mcptools_shell_command() {
        for program in GUARDED_PROGRAMS {
            let call = format!("{program} linear issue get X");
            assert_eq!(
                effect(SessionRules::Unattended, "shell", &call),
                "ask",
                "{call}"
            );
        }
    }

    #[test]
    fn unattended_session_asks_before_a_subagent() {
        assert_eq!(
            effect(SessionRules::Unattended, "subagent", "general"),
            "ask"
        );
    }

    #[test]
    fn unattended_session_asks_before_mcptools_execute_and_call_tool() {
        for tool in ["execute", "call_tool"] {
            let action = format!("{MCPTOOLS_SERVER}_{tool}");
            assert_eq!(
                effect(SessionRules::Unattended, &action, "*"),
                "ask",
                "{action}"
            );
        }
        assert_eq!(
            effect(SessionRules::Unattended, "servers_execute", "*"),
            "allow"
        );
    }

    #[test]
    fn unattended_session_still_allows_work_in_the_worktree() {
        for (action, resource) in [
            ("edit", "src/lib.rs"),
            ("read", "src/lib.rs"),
            ("shell", "cargo test"),
            ("shell", "git commit -m x"),
            ("shell", "gh issue view 1"),
            ("ralph-worker_report", "*"),
        ] {
            assert_eq!(
                effect(SessionRules::Unattended, action, resource),
                "allow",
                "{action} {resource}"
            );
        }
        assert_eq!(effect(SessionRules::Unattended, "question", "*"), "deny");
    }

    #[test]
    fn attended_session_rules_are_unchanged() {
        assert_eq!(
            session_permissions(SessionRules::Attended),
            json!([
                { "action": "*", "resource": "*", "effect": "allow" },
                { "action": "question", "resource": "*", "effect": "deny" },
            ])
        );
    }

    #[test]
    fn a_scheduled_spawn_gets_unattended_rules() {
        let mut request = OpencodeSpawn {
            worktree: PathBuf::from("/w"),
            inbox: PathBuf::from("/i"),
            model: "a/m".parse().unwrap(),
            task: "t".to_string(),
            at: 7,
            snapshots: false,
            scheduled: true,
        };
        assert_eq!(request.session_rules(), SessionRules::Unattended);
        request.scheduled = false;
        assert_eq!(request.session_rules(), SessionRules::Attended);
    }

    fn asked() -> PermissionAsked {
        PermissionAsked {
            id: "per_1".to_string(),
            session_id: "ses_1".to_string(),
            action: "shell".to_string(),
            resources: vec!["touch x".to_string()],
            save: Vec::new(),
        }
    }

    #[test]
    fn permission_reply_path_names_the_session_and_request() {
        assert_eq!(
            permission_reply_path("ses_1", "per_1"),
            "/api/session/ses_1/permission/per_1/reply"
        );
    }

    #[test]
    fn answer_decision_maps_an_option_id_to_the_named_request() {
        let pending = [
            asked(),
            PermissionAsked {
                id: "per_2".to_string(),
                ..asked()
            },
        ];
        assert_eq!(
            answer_decision(&pending, " per_2 ", " always \n"),
            Ok(("per_2".to_string(), PermissionDecision::Always))
        );
        assert_eq!(
            answer_decision(&pending, "per_1", "once"),
            Ok(("per_1".to_string(), PermissionDecision::Once))
        );
        assert_eq!(
            answer_decision(&pending, "per_2", "reject"),
            Ok(("per_2".to_string(), PermissionDecision::Reject))
        );
    }

    #[test]
    fn answer_decision_refuses_unknown_options_and_stale_requests() {
        let pending = [asked()];
        let unknown = answer_decision(&pending, "per_1", "yes").unwrap_err();
        assert!(unknown.contains("once, always, reject"), "{unknown}");
        assert_eq!(
            answer_decision(&pending, "per_9", "once").unwrap_err(),
            "stale request per_9; pending: per_1"
        );
        assert_eq!(
            answer_decision(&[], "per_1", "once").unwrap_err(),
            "stale request per_1; pending: none"
        );
    }

    #[test]
    fn opencode_close_waits_for_both_owner_and_session_record() {
        let early = Duration::from_secs(1);
        assert_eq!(opencode_close_handoff(true, true, early), Handoff::Pending);
        assert_eq!(opencode_close_handoff(false, true, early), Handoff::Pending);
        assert_eq!(opencode_close_handoff(true, false, early), Handoff::Pending);
        assert_eq!(opencode_close_handoff(false, false, early), Handoff::Done);
    }

    #[test]
    fn opencode_close_times_out_while_either_file_remains() {
        let late = crate::worker::HANDOFF_TIMEOUT;
        assert_eq!(opencode_close_handoff(false, true, late), Handoff::TimedOut);
        assert_eq!(opencode_close_handoff(true, false, late), Handoff::TimedOut);
        assert_eq!(opencode_close_handoff(false, false, late), Handoff::Done);
    }

    #[test]
    fn session_missing_matches_a_404_only() {
        assert!(session_missing(
            r#"HTTP 404: {"_tag":"SessionNotFoundError"}"#
        ));
        assert!(!session_missing("HTTP 500: boom"));
    }

    #[test]
    fn transient_request_errors_are_retryable_statuses_only() {
        assert!(transient_request_error("HTTP 404: not found"));
        assert!(transient_request_error("HTTP 503: busy"));
        assert!(transient_request_error("HTTP 429: slow down"));
        assert!(!transient_request_error("HTTP 400: bad"));
        assert!(!transient_request_error("HTTP 409: exists"));
        assert!(!transient_request_error("connection refused"));
        assert!(!transient_request_error("HTTP "));
    }
}
