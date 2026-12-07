use super::{ActivityState, REPORT_REMINDER};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
struct StopPayload {
    stop_hook_active: Option<bool>,
    background_tasks: Option<Vec<Value>>,
}

#[derive(Deserialize)]
pub struct StopSession {
    pub session_id: String,
    pub transcript_path: std::path::PathBuf,
}

pub fn parse_stop_session(payload: &str) -> Result<StopSession, String> {
    serde_json::from_str(payload).map_err(|e| format!("Stop hook input has no transcript: {e}"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopDecision {
    AllowBackground,
    GiveUp,
    ConsumeMarker,
    Block,
    FailOpen(String),
}

pub fn stop_decision(payload: &str, reported: bool) -> StopDecision {
    let payload: StopPayload = match serde_json::from_str(payload) {
        Ok(payload) => payload,
        Err(e) => return StopDecision::FailOpen(format!("unreadable Stop hook input: {e}")),
    };
    if payload
        .background_tasks
        .is_some_and(|tasks| !tasks.is_empty())
    {
        return StopDecision::AllowBackground;
    }
    if reported {
        return StopDecision::ConsumeMarker;
    }
    match payload.stop_hook_active {
        Some(false) => StopDecision::Block,
        Some(true) => StopDecision::GiveUp,
        None => StopDecision::FailOpen("Stop hook input has no stop_hook_active".to_string()),
    }
}

pub fn stop_activity_state(decision: &StopDecision) -> ActivityState {
    match decision {
        StopDecision::AllowBackground => ActivityState::Background,
        _ => ActivityState::Idle,
    }
}

pub fn stop_block_output() -> Value {
    json!({"decision": "block", "reason": REPORT_REMINDER})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn stop_activity_state_is_background_only_for_allow_background() {
        assert_eq!(
            stop_activity_state(&StopDecision::AllowBackground),
            ActivityState::Background
        );
        for decision in [
            StopDecision::GiveUp,
            StopDecision::ConsumeMarker,
            StopDecision::Block,
            StopDecision::FailOpen("x".into()),
        ] {
            assert_eq!(stop_activity_state(&decision), ActivityState::Idle);
        }
    }

    #[test]
    fn stop_decision_blocks_only_an_unreported_first_stop() {
        assert_eq!(
            stop_decision(r#"{"stop_hook_active":false}"#, false),
            StopDecision::Block
        );
        assert_eq!(
            stop_decision(r#"{"stop_hook_active":true}"#, false),
            StopDecision::GiveUp
        );
        assert_eq!(
            stop_decision(r#"{"stop_hook_active":false}"#, true),
            StopDecision::ConsumeMarker
        );
        assert_eq!(
            stop_decision(r#"{"stop_hook_active":true}"#, true),
            StopDecision::ConsumeMarker
        );
    }

    #[test]
    fn stop_decision_reads_fields_whatever_the_layout() {
        let spaced = "{\n  \"last_assistant_message\" : \"say \\\"stop_hook_active\\\": true\",\n  \"background_tasks\" : [ ],\n  \"stop_hook_active\" :  false\n}";
        assert_eq!(stop_decision(spaced, false), StopDecision::Block);
        let nested = r#"{"tool_input":{"stop_hook_active":true},"stop_hook_active":false}"#;
        assert_eq!(stop_decision(nested, false), StopDecision::Block);
    }

    #[test]
    fn stop_decision_waits_for_background_tasks_and_keeps_the_marker() {
        let busy = r#"{"stop_hook_active":false,"background_tasks":[{"id":"x"}]}"#;
        assert_eq!(stop_decision(busy, false), StopDecision::AllowBackground);
        assert_eq!(stop_decision(busy, true), StopDecision::AllowBackground);
        let idle = r#"{"stop_hook_active":false,"background_tasks":null}"#;
        assert_eq!(stop_decision(idle, false), StopDecision::Block);
    }

    #[test]
    fn stop_decision_fails_open_on_bad_input() {
        for payload in ["", "not json", r#"{"stop_hook_active":"no"}"#, "{}"] {
            assert!(
                matches!(stop_decision(payload, false), StopDecision::FailOpen(_)),
                "{payload}"
            );
        }
        assert!(matches!(
            stop_decision("not json", true),
            StopDecision::FailOpen(_)
        ));
        assert_eq!(stop_decision("{}", true), StopDecision::ConsumeMarker);
    }

    #[test]
    fn stop_session_reads_the_session_and_transcript() {
        let session =
            parse_stop_session(r#"{"session_id":"s1","transcript_path":"/t/s1.jsonl","x":1}"#)
                .unwrap();
        assert_eq!(session.session_id, "s1");
        assert_eq!(session.transcript_path, Path::new("/t/s1.jsonl"));
        assert!(parse_stop_session("{}").is_err());
    }

    #[test]
    fn stop_block_output_carries_the_reminder() {
        assert_eq!(
            stop_block_output(),
            json!({"decision": "block", "reason": REPORT_REMINDER})
        );
    }
}
