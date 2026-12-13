use super::*;
use crate::disk_files::DiskFiles;
use ralph_core::chat_backend::CLAUDE;
use ralph_core::chat_cut_off::{cut_off_rows, NOTE};
use ralph_core::chat_local::notice_record;
use ralph_core::chat_memory::Role;
use ralph_core::chunk::{ChunkType, ParsedChunk};
use ralph_core::stream::blocks::{StreamCollector, StreamProcessorResult, VerboseToolsConfig};
use std::time::Duration;

#[test]
fn thinking_is_excluded_from_recorded_reply() {
    let mut processor = StreamCollector::new(false, VerboseToolsConfig::new());
    processor.process_line(r#"{"type":"assistant","message":{"id":"m","content":[{"type":"thinking","thinking":"PRIVATE-THOUGHT-J7Q"},{"type":"text","text":"normal reply"}]}}"#, &DiskFiles);
    let (_, result) = processor.finish(&DiskFiles);
    assert_eq!(result.unreadable_lines, 0);
    let reply = ralph_core::stream::blocks::extract_response_text(&result.output_blocks);
    assert_eq!(reply.as_deref(), Some("normal reply"));
    assert!(!format!("{:?}", result.output_blocks).contains("PRIVATE-THOUGHT-J7Q"));
}

#[test]
fn background_runs_use_the_executable_the_client_gave() {
    let store = std::env::temp_dir();
    let command =
        background_command(Some(Path::new("/opt/ralph/bin/ralph")), Vec::new(), &store).unwrap();
    assert_eq!(command.get_program(), "/opt/ralph/bin/ralph");
}

#[test]
fn background_runs_fail_without_an_executable() {
    let store = std::env::temp_dir();
    assert!(background_command(None, Vec::new(), &store).is_err());
}

fn cut() -> CutTurn {
    CutTurn {
        trigger: Trigger::User,
        lines: vec!["hi".to_string()],
        log_len: 0,
    }
}

#[test]
fn an_exit_leaves_the_line_and_the_note_to_record() {
    let left = left_behind(&Ok(TurnOutcome::Exit), cut());
    assert_eq!(left, Leftover::Known(cut()));
    let roles_and_texts = cut_off_rows(&left, &[]);
    assert_eq!(
        roles_and_texts,
        [
            (Role::User, "hi".to_string()),
            (Role::User, notice_record(NOTE))
        ]
    );
}

#[test]
fn a_cancelled_failed_or_answered_turn_leaves_nothing_to_record() {
    for outcome in [
        Ok(TurnOutcome::Unanswered),
        Ok(TurnOutcome::Replied),
        Err("chat turn failed".into()),
    ] {
        assert_eq!(left_behind(&outcome, cut()), Leftover::None, "{outcome:?}");
    }
}

fn finished(session_id: Option<&str>, model: Option<&str>) -> StreamingSubprocessResult {
    StreamingSubprocessResult {
        exit_code: 0,
        stderr: String::new(),
        stream_result: StreamProcessorResult {
            metadata: IterationMetadata {
                session_id: session_id.and_then(ralph_core::stream::SessionId::parse),
                model: model.and_then(ralph_core::stream::ModelName::parse),
            },
            ..Default::default()
        },
        request_at: None,
        cost_before: None,
        logged_before: None,
    }
}

#[test]
fn turn_row_names_the_model_from_the_claude_init_line() {
    let mut processor = StreamCollector::new(false, VerboseToolsConfig::new());
    [
        r#"{"type":"system","subtype":"init","session_id":"s1","tools":["Task","Bash","mcp__chat__help"],"mcp_servers":[{"name":"chat","status":"connected"}],"model":"claude-haiku-5-5","permissionMode":"default","slash_commands":["compact"],"agents":["general-purpose"]}"#,
        r#"{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.0018,"usage":{"input_tokens":3,"output_tokens":5},"session_id":"s1"}"#,
    ]
    .iter()
    .for_each(|line| {
        processor.process_line(line, &DiskFiles);
    });
    let result = Ok(StreamingSubprocessResult {
        exit_code: 0,
        stderr: String::new(),
        stream_result: processor.finish(&DiskFiles).1,
        request_at: None,
        cost_before: None,
        logged_before: None,
    });
    let identity = carry_metadata(&IterationMetadata::new(), true, &turn_metadata(&result));
    let costs = &result.as_ref().unwrap().stream_result.costs;
    let row = usage_record(
        CallSite::Turn {
            trigger: Trigger::User,
        },
        "t".into(),
        costs,
        &identity,
        &CLAUDE,
    )
    .unwrap();
    let row = serde_json::to_value(row).unwrap();
    assert_eq!(row["model"], "claude-haiku-5-5");
    assert_eq!(row["session_id"], "s1");
}

const PROBE_RESULT: &str = r#"{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.0024732699999999996,"duration_ms":4404,"session_id":"47488cc1","usage":{"input_tokens":2,"cache_creation_input_tokens":10086,"cache_read_input_tokens":6887,"output_tokens":774,"output_tokens_details":{"thinking_tokens":565},"cache_creation":{"ephemeral_1h_input_tokens":10086,"ephemeral_5m_input_tokens":0}}}"#;

fn probe_partial() -> StreamingSubprocessResult {
    let mut processor = StreamCollector::new(false, VerboseToolsConfig::new());
    processor.process_line(PROBE_RESULT, &DiskFiles);
    StreamingSubprocessResult {
        exit_code: 1,
        stderr: String::new(),
        stream_result: processor.finish(&DiskFiles).1,
        request_at: None,
        cost_before: None,
        logged_before: None,
    }
}

fn recorded_cache_writes(
    result: &Result<StreamingSubprocessResult, SubprocessError>,
) -> Option<u64> {
    recorded(result)
        .and_then(|turn| turn.stream_result.costs.usage.as_ref())
        .and_then(|usage| usage.cache_creation_input_tokens)
}

#[test]
fn a_cancelled_turn_with_a_result_still_records_its_usage() {
    let cancelled = Ok(probe_partial());
    assert_eq!(recorded_cache_writes(&cancelled), Some(10086));
}

#[test]
fn an_interrupted_or_timed_out_turn_records_its_partial_usage() {
    let interrupted = Err(SubprocessError::Interrupted {
        partial_result: Box::new(probe_partial()),
    });
    assert_eq!(recorded_cache_writes(&interrupted), Some(10086));
    let timed_out = Err(timeout(probe_partial()));
    assert_eq!(recorded_cache_writes(&timed_out), Some(10086));
    let stale = Err(SubprocessError::Stale);
    assert_eq!(recorded_cache_writes(&stale), None);
}

fn previous() -> IterationMetadata {
    IterationMetadata {
        session_id: ralph_core::stream::SessionId::parse("old"),
        model: ralph_core::stream::ModelName::parse("old-model"),
    }
}

fn timeout(partial: StreamingSubprocessResult) -> SubprocessError {
    SubprocessError::Timeout {
        timeout_secs: 1,
        partial_result: Box::new(partial),
    }
}

#[test]
fn turn_metadata_reads_a_finished_turn() {
    let result = Ok(finished(Some("s1"), Some("m1")));
    let meta = turn_metadata(&result);
    assert_eq!(meta.session_id, ralph_core::stream::SessionId::parse("s1"));
    assert_eq!(meta.model, ralph_core::stream::ModelName::parse("m1"));
}

#[test]
fn turn_metadata_reads_a_timeout_partial() {
    let result = Err(timeout(finished(Some("s2"), None)));
    let meta = turn_metadata(&result);
    assert_eq!(meta.session_id, ralph_core::stream::SessionId::parse("s2"));
    assert_eq!(meta.model, None);
}

#[test]
fn turn_metadata_reads_an_interrupted_partial() {
    let result = Err(SubprocessError::Interrupted {
        partial_result: Box::new(finished(Some("s3"), None)),
    });
    assert_eq!(
        turn_metadata(&result).session_id,
        ralph_core::stream::SessionId::parse("s3")
    );
}

#[test]
fn turn_metadata_is_empty_for_stale() {
    let result = Err(SubprocessError::Stale);
    assert_eq!(turn_metadata(&result), IterationMetadata::new());
}

#[test]
fn launched_stale_turn_clears_previous_identity() {
    let result = Err(SubprocessError::Stale);
    let carried = carry_metadata(&previous(), true, &turn_metadata(&result));
    assert_eq!(carried.session_id, None);
    assert_eq!(carried.model, None);
}

#[test]
fn reused_failed_turn_keeps_previous_identity() {
    let result = Err(SubprocessError::Stale);
    let carried = carry_metadata(&previous(), false, &turn_metadata(&result));
    assert_eq!(
        carried.session_id,
        ralph_core::stream::SessionId::parse("old")
    );
    assert_eq!(
        carried.model,
        ralph_core::stream::ModelName::parse("old-model")
    );
}

#[test]
fn launched_timeout_takes_partial_session_id() {
    let result = Err(timeout(finished(Some("new"), None)));
    let carried = carry_metadata(&previous(), true, &turn_metadata(&result));
    assert_eq!(
        carried.session_id,
        ralph_core::stream::SessionId::parse("new")
    );
    assert_eq!(carried.model, None);
}

#[test]
fn process_turns_stay_when_no_session_ran() {
    assert_eq!(next_process_turns(false, false, 4), 4);
    assert_eq!(next_process_turns(false, true, 4), 4);
}

#[test]
fn process_turns_restart_at_one_on_a_launch() {
    assert_eq!(next_process_turns(true, true, 4), 1);
}

#[test]
fn process_turns_grow_on_a_reused_session() {
    assert_eq!(next_process_turns(true, false, 4), 5);
}

#[test]
fn completed_turn_keeps_session() {
    assert!(keeps_session(&TurnEnd::Completed));
}

#[test]
fn cancelled_turn_drops_session() {
    assert!(!keeps_session(&TurnEnd::Cancelled));
}

#[test]
fn exit_keeps_session() {
    assert!(keeps_session(&TurnEnd::Exit));
}

#[test]
fn reused_session_that_is_stale_relaunches() {
    assert!(relaunch(true, &Err::<(), _>(SubprocessError::Stale)));
}

#[test]
fn fresh_session_that_is_stale_does_not_relaunch() {
    assert!(!relaunch(false, &Err::<(), _>(SubprocessError::Stale)));
}

#[test]
fn reused_session_with_leftover_result_relaunches() {
    assert!(relaunch(
        true,
        &Err::<(), _>(SubprocessError::LeftoverResult)
    ));
}

#[test]
fn fresh_session_with_leftover_result_does_not_relaunch() {
    assert!(!relaunch(
        false,
        &Err::<(), _>(SubprocessError::LeftoverResult)
    ));
}

#[test]
fn reused_session_with_other_error_does_not_relaunch() {
    assert!(!relaunch(true, &Err::<(), _>(SubprocessError::Signaled)));
}

#[test]
fn reused_session_that_succeeds_does_not_relaunch() {
    assert!(!relaunch(true, &Ok::<_, SubprocessError>(())));
}

#[test]
fn stale_error_message_names_the_exit() {
    assert_eq!(
        SubprocessError::Stale.to_string(),
        "claude process exited before the turn"
    );
}

#[test]
fn leftover_result_error_message_names_the_leftover() {
    assert_eq!(
        SubprocessError::LeftoverResult.to_string(),
        "claude process wrote a result after the last turn"
    );
}

#[test]
fn only_a_replied_turn_is_timed_ok() {
    type Outcome = Result<TurnOutcome, Box<dyn std::error::Error>>;
    let ok = |outcome: Outcome| turn_ok(&outcome);
    assert!(ok(Ok(TurnOutcome::Replied)));
    assert!(!ok(Ok(TurnOutcome::Unanswered)));
    assert!(!ok(Ok(TurnOutcome::Exit)));
    assert!(!ok(Err("store".into())));
}

#[test]
fn a_turn_row_for_a_failed_turn_keeps_the_waits_and_says_not_ok() {
    use ralph_core::chat_memory::{turn_row, TimingKey};
    let timing = TurnTiming::default()
        .with_memory_wait(Duration::from_millis(12))
        .with_outage_wait(Duration::from_millis(30));
    let key = TimingKey {
        store: "/s",
        run: Some("r"),
        at: chrono::Utc::now(),
    };
    let line = ralph_core::chat_memory::encode_timing(&turn_row(
        &key,
        Duration::from_millis(80),
        &timing,
        false,
    ))
    .unwrap();
    let value: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(value["ok"], false);
    assert_eq!(value["memory_wait_ms"], 12);
    assert_eq!(value["outage_retries"], 1);
}

#[test]
fn only_worker_turns_log_before_the_reply() {
    assert!(logged_before_reply(Trigger::Worker));
    assert!(!logged_before_reply(Trigger::User));
}

#[test]
fn unanswered_turn_restores_the_draft() {
    assert_eq!(
        draft_after(TurnOutcome::Unanswered, "hi".into()),
        Some("hi".into())
    );
    assert_eq!(draft_after(TurnOutcome::Replied, "hi".into()), None);
    assert_eq!(draft_after(TurnOutcome::Exit, "hi".into()), None);
}

#[test]
fn rule_follows_shown_output_only() {
    assert!(!shown_output(&[]));
    assert!(!shown_output(&[OutputBlock::Separator]));
    assert!(shown_output(&[
        OutputBlock::Separator,
        OutputBlock::text(ParsedChunk {
            chunk_type: ChunkType::Prose,
            content: "x".to_string(),
        })
    ]));
}

fn no_reply_message(unreadable_lines: usize) -> Option<String> {
    let mut result = finished(None, None);
    result.stream_result.unreadable_lines = unreadable_lines;
    turn_reply(&result).err().map(|none| none.message())
}

#[test]
fn a_turn_with_no_reply_text_does_not_report_exit_0() {
    assert_eq!(
        no_reply_message(0).as_deref(),
        Some("chat turn failed: no reply text")
    );
}

#[test]
fn a_turn_with_no_reply_text_names_the_unreadable_lines() {
    assert_eq!(
        no_reply_message(2).as_deref(),
        Some("chat turn failed: no reply text (2 unreadable output lines)")
    );
}

fn denied() -> Vec<Denied> {
    vec![Denied {
        tool: "\"write_file\"".to_string(),
        summary: "\"File no.txt\"".to_string(),
    }]
}

fn after_a_deny(result: &StreamingSubprocessResult) -> Result<Reply, NoReply> {
    settled_reply(turn_reply(result), denied())
}

#[test]
fn a_denied_turn_with_no_text_is_not_a_failure() {
    for stop_reason in ["end_turn", "cancelled", "refusal"] {
        let mut result = finished(None, None);
        result.stream_result.costs.terminal_reason =
            Some(ralph_core::stream::TerminalReason::parse(stop_reason));
        assert!(
            matches!(after_a_deny(&result), Ok(Reply::Denied(_))),
            "{stop_reason}"
        );
    }
}

#[test]
fn a_denied_turn_is_timed_ok() {
    assert!(turn_ok(&Ok(TurnOutcome::Denied)));
}

#[test]
fn a_denied_turn_logs_a_notice_and_no_reply() {
    let rows = Denials::new(denied()).map(|denials| Reply::Denied(denials).rows());
    assert_eq!(
        rows,
        Some(vec![(
            Role::User,
            "[ralph] Denied by the person: \"write_file\" \"File no.txt\". The turn ended with no reply."
                .to_string()
        )])
    );
}

#[test]
fn an_empty_reply_without_a_deny_still_fails() {
    assert_eq!(
        settled_reply(turn_reply(&finished(None, None)), Vec::new()),
        Err(NoReply::NoText {
            unreadable_lines: 0
        })
    );
}

#[test]
fn a_deny_does_not_hide_a_failed_exit_or_full_context() {
    let mut failed = finished(None, None);
    failed.exit_code = 7;
    assert_eq!(
        after_a_deny(&failed).map_err(|none| none.message()),
        Err("chat turn failed (exit 7)".to_string())
    );
    let mut full = finished(None, None);
    full.stream_result.costs.terminal_reason =
        Some(ralph_core::stream::TerminalReason::BlockingLimit);
    assert_eq!(after_a_deny(&full), Err(NoReply::ContextFull));
}

#[test]
fn a_deny_with_unreadable_lines_still_fails() {
    let mut result = finished(None, None);
    result.stream_result.unreadable_lines = 2;
    assert_eq!(
        after_a_deny(&result),
        Err(NoReply::NoText {
            unreadable_lines: 2
        })
    );
}

#[test]
fn a_denied_turn_restores_no_draft() {
    assert_eq!(draft_after(TurnOutcome::Denied, "hi".into()), None);
}

fn replying(exit_code: i32, terminal_reason: Option<&str>) -> StreamingSubprocessResult {
    let mut result = finished(None, None);
    result.exit_code = exit_code;
    result.stream_result.costs.terminal_reason =
        terminal_reason.map(ralph_core::stream::TerminalReason::parse);
    result.stream_result.output_blocks = vec![OutputBlock::text(ParsedChunk {
        chunk_type: ChunkType::Prose,
        content: "hello".to_string(),
    })];
    result
}

#[test]
fn a_successful_turn_with_text_returns_the_reply() {
    assert_eq!(turn_reply(&replying(0, None)), Ok("hello".to_string()));
}

#[test]
fn a_failed_result_with_text_keeps_its_exit_code() {
    assert_eq!(
        turn_reply(&replying(7, None)).map_err(|none| none.message()),
        Err("chat turn failed (exit 7)".to_string())
    );
}

#[test]
fn a_full_context_wins_over_a_failed_result() {
    assert_eq!(
        turn_reply(&replying(1, Some("blocking_limit"))),
        Err(NoReply::ContextFull)
    );
}

#[test]
fn only_a_full_context_resets_for_tokens() {
    let failed = NonZeroI32::new(1).map(|exit_code| NoReply::ErrorExit { exit_code });
    assert_eq!(NoReply::ContextFull.reset_reason(), ResetReason::Tokens);
    assert_eq!(
        failed.map(|none| none.reset_reason()),
        Some(ResetReason::Restart)
    );
    assert_eq!(
        NoReply::NoText {
            unreadable_lines: 0
        }
        .reset_reason(),
        ResetReason::Restart
    );
}

#[test]
fn one_unreadable_line_is_named_in_the_singular() {
    assert_eq!(
        no_reply_message(1).as_deref(),
        Some("chat turn failed: no reply text (1 unreadable output line)")
    );
}
