use super::*;
use crate::wire::usage::{CacheTier, CacheWrite};
use crate::worker::Verdict;
use crate::worker::{Action, Turns, REPORT_REMINDER};
use serde_json::{json, Value};
use std::path::Path;

const SUCCESS: &str = include_str!("fixtures/success.jsonl");
const TOOL: &str = include_str!("fixtures/tool.jsonl");
const INTERRUPTED: &str = include_str!("fixtures/interrupted.jsonl");
const CRASH: &str = include_str!("fixtures/crash.jsonl");
const VARIANT: &str = "composer-2";
const SESSION: &str = "2f0c6c1e-6a51-4c1f-9d57-0b3a8e1f4c21";

fn decode(text: &str) -> Vec<PrintEvent> {
    text.lines()
        .map(|line| decode_print_line(line, VARIANT))
        .collect()
}

fn fold(text: &str, sigint_sent: bool) -> (Vec<PrintEvent>, ExitOutcome) {
    let events = decode(text);
    let saw_result = events
        .iter()
        .any(|event| matches!(event, PrintEvent::Result { .. }));
    (events, exit_outcome(saw_result, sigint_sent))
}

fn expected_usage() -> ModelUsage {
    ModelUsage {
        model: VARIANT.to_string(),
        usage: Usage {
            input_uncached: 8680,
            cache_read: 6016,
            cache_writes: vec![],
            output: 36,
            reasoning: None,
            other: vec![],
        },
        long_prompt: false,
    }
}

fn options(resume: Option<&str>) -> PrintArgs<'_> {
    PrintArgs {
        workspace: Path::new("/tmp/work"),
        model: VARIANT,
        resume,
        sandbox: false,
    }
}

#[test]
fn success_yields_session_activity_and_usage() {
    let (events, outcome) = fold(SUCCESS, false);
    assert_eq!(events[0], PrintEvent::Init(SESSION.to_string()));
    assert_eq!(events[1], PrintEvent::Activity);
    assert_eq!(
        events[2],
        PrintEvent::Result {
            end: TurnEnd::Succeeded,
            usage: Some(expected_usage())
        }
    );
    assert_eq!(outcome, ExitOutcome::Ended);
}

#[test]
fn tool_calls_are_activity() {
    let (events, outcome) = fold(TOOL, false);
    assert_eq!(events[1], PrintEvent::Activity);
    assert_eq!(events[2], PrintEvent::Activity);
    assert_eq!(outcome, ExitOutcome::Ended);
}

#[test]
fn interrupted_turn_has_no_result() {
    let (events, outcome) = fold(INTERRUPTED, true);
    assert!(events
        .iter()
        .all(|event| !matches!(event, PrintEvent::Result { .. })));
    assert_eq!(outcome, ExitOutcome::Interrupted);
}

#[test]
fn crash_is_process_gone() {
    let (events, outcome) = fold(CRASH, false);
    assert_eq!(events[0], PrintEvent::Init(SESSION.to_string()));
    assert_eq!(outcome, ExitOutcome::ProcessGone);
}

#[test]
fn result_wins_over_sigint() {
    assert_eq!(exit_outcome(true, true), ExitOutcome::Ended);
}

#[test]
fn error_result_fails_the_turn() {
    let line = r#"{"type":"result","subtype":"error","is_error":true,"result":"boom"}"#;
    assert_eq!(
        decode_print_line(line, VARIANT),
        PrintEvent::Result {
            end: TurnEnd::Failed {
                message: "boom".to_string(),
                transient: false
            },
            usage: None
        }
    );
}

#[test]
fn malformed_and_unknown_lines_are_ignored() {
    for line in [
        "",
        "not json",
        "{",
        "[]",
        "{\"type\":\"mystery\"}",
        "{\"type\":\"system\",\"subtype\":\"other\"}",
        "{\"type\":\"system\",\"subtype\":\"init\"}",
    ] {
        assert_eq!(
            decode_print_line(line, VARIANT),
            PrintEvent::Ignored,
            "{line}"
        );
    }
}

#[test]
fn argv_first_turn_has_no_resume() {
    let args = print_args(&options(None));
    assert_eq!(
        args,
        [
            "-p",
            "--output-format",
            "stream-json",
            "--trust",
            "--approve-mcps",
            "--workspace",
            "/tmp/work",
            "--model",
            VARIANT,
            "--force"
        ]
    );
}

#[test]
fn scheduled_cursor_print_args_enable_sandbox() {
    let args = print_args(&PrintArgs {
        sandbox: true,
        ..options(None)
    });
    assert!(
        args.windows(2).any(|pair| pair == ["--sandbox", "enabled"]),
        "{args:?}"
    );
    assert_eq!(args.last().map(String::as_str), Some("--force"));
}

#[test]
fn argv_resume_adds_chat_id() {
    let args = print_args(&options(Some(SESSION)));
    let at = args.iter().position(|arg| arg == "--resume").unwrap();
    assert_eq!(args[at + 1], SESSION);
}

#[test]
fn argv_never_carries_a_prompt() {
    let args = print_args(&options(Some(SESSION)));
    assert!(args.iter().all(|arg| arg.starts_with("--")
        || arg == "-p"
        || arg == "stream-json"
        || arg == "/tmp/work"
        || arg == VARIANT
        || arg == SESSION));
}

#[test]
fn usage_maps_the_four_counters() {
    let usage = json!({"inputTokens":1,"outputTokens":2,"cacheReadTokens":3,"cacheWriteTokens":4});
    let mapped = map_print_usage(&usage, VARIANT).unwrap();
    assert_eq!(mapped.usage.input_uncached, 1);
    assert_eq!(mapped.usage.output, 2);
    assert_eq!(mapped.usage.cache_read, 3);
    assert_eq!(
        mapped.usage.cache_writes,
        [CacheWrite {
            tier: CacheTier::Unspecified,
            tokens: 4
        }]
    );
    assert_eq!(mapped.model, VARIANT);
}

#[test]
fn missing_usage_keys_give_none() {
    for usage in [
        json!(null),
        json!({}),
        json!({"inputTokens":1,"outputTokens":2,"cacheReadTokens":3}),
        json!({"inputTokens":"x","outputTokens":2,"cacheReadTokens":3,"cacheWriteTokens":0}),
    ] {
        assert_eq!(map_print_usage(&usage, VARIANT), None, "{usage}");
    }
}

#[test]
fn a_result_decides_the_turn_end_whatever_the_exit() {
    let failed = TurnEnd::Failed {
        message: "boom".to_string(),
        transient: false,
    };
    assert_eq!(
        turn_end_for(ExitOutcome::Ended, Some(failed.clone())),
        failed
    );
    assert_eq!(
        turn_end_for(ExitOutcome::Ended, Some(TurnEnd::Succeeded)),
        TurnEnd::Succeeded
    );
}

#[test]
fn an_interrupted_exit_ends_the_turn_interrupted() {
    assert_eq!(
        turn_end_for(ExitOutcome::Interrupted, None),
        TurnEnd::Interrupted
    );
}

#[test]
fn an_exit_without_a_result_fails_the_turn() {
    let (events, outcome) = fold(CRASH, false);
    assert!(matches!(
        turn_end_for(outcome, result_end(&events)),
        TurnEnd::Failed { .. }
    ));
}

#[test]
fn the_interrupted_fixture_ends_interrupted() {
    let (events, outcome) = fold(INTERRUPTED, true);
    assert_eq!(
        turn_end_for(outcome, result_end(&events)),
        TurnEnd::Interrupted
    );
}

#[test]
fn an_init_names_the_chat_and_a_different_one_replaces_it() {
    let init = |id: &str| PrintEvent::Init(id.to_string());
    assert_eq!(next_chat(None, &init("a")), Some("a".to_string()));
    assert_eq!(next_chat(Some("a"), &init("b")), Some("b".to_string()));
    assert_eq!(next_chat(Some("a"), &init("a")), Some("a".to_string()));
    assert_eq!(next_chat(None, &PrintEvent::Activity), None);
    assert_eq!(
        next_chat(Some("a"), &PrintEvent::Activity),
        Some("a".to_string())
    );
}

#[test]
fn the_first_turn_has_no_resume_and_later_turns_resume_the_chat() {
    let args = |resume| {
        print_args(&PrintArgs {
            workspace: Path::new("/w"),
            model: "m",
            resume,
            sandbox: false,
        })
    };
    assert!(!args(None).contains(&"--resume".to_string()));
    let later = args(Some(SESSION));
    let at = later.iter().position(|arg| arg == "--resume").unwrap();
    assert_eq!(later[at + 1], SESSION);
}

#[test]
fn the_model_falls_back_to_auto() {
    assert_eq!(print_model(Some("composer-2")), "composer-2");
    assert_eq!(print_model(None), "auto");
}

#[test]
fn mcp_json_adds_the_server_to_an_empty_file() {
    let server = json!({"command": "ralph", "args": ["worker-mcp"]});
    let text = cursor_mcp_json(None, &server);
    let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(parsed["mcpServers"]["ralph-worker"], server);
}

#[test]
fn mcp_json_keeps_other_servers_and_replaces_ours() {
    let server = json!({"command": "ralph", "args": ["worker-mcp"]});
    let existing = r#"{"extra": 1, "mcpServers": {"other": {"command": "x"}, "ralph-worker": {"command": "old"}}}"#;
    let parsed: serde_json::Value =
        serde_json::from_str(&cursor_mcp_json(Some(existing), &server)).unwrap();
    assert_eq!(parsed["extra"], 1);
    assert_eq!(parsed["mcpServers"]["other"], json!({"command": "x"}));
    assert_eq!(parsed["mcpServers"]["ralph-worker"], server);
}

#[test]
fn mcp_json_replaces_an_unreadable_file() {
    let server = json!({"command": "ralph", "args": []});
    for existing in ["not json", "[]", "null"] {
        let parsed: serde_json::Value =
            serde_json::from_str(&cursor_mcp_json(Some(existing), &server)).unwrap();
        assert_eq!(parsed["mcpServers"]["ralph-worker"], server, "{existing}");
    }
}

fn result_end(events: &[PrintEvent]) -> Option<TurnEnd> {
    events.iter().find_map(|event| match event {
        PrintEvent::Result { end, .. } => Some(end.clone()),
        _ => None,
    })
}

#[test]
fn a_result_usage_becomes_a_cursor_worker_ledger_row() {
    let usage =
        json!({"inputTokens":8680,"outputTokens":36,"cacheReadTokens":6016,"cacheWriteTokens":0});
    let mapped = map_print_usage(&usage, VARIANT).unwrap();
    let row = print_usage_record(
        CallSite::Worker {
            worker_id: "w1".to_string(),
            turn_id: Some(4),
        },
        "2026-01-01T00:00:00Z".to_string(),
        Some(SESSION.to_string()),
        &mapped,
    );
    let value = serde_json::to_value(&row).unwrap();
    assert_eq!(value["input_tokens"], 8680);
    assert_eq!(value["cache_read_input_tokens"], 6016);
    assert_eq!(value["cache_creation_input_tokens"], 0);
    assert_eq!(value["output_tokens"], 36);
    assert_eq!(value["role"], "worker");
    assert_eq!(value["kind"], "worker");
    assert_eq!(value["worker_id"], "w1");
    assert_eq!(value["turn_id"], 4);
    assert_eq!(value["harness"], "cursor");
    assert_eq!(value["model"], VARIANT);
    assert_eq!(value["session_id"], SESSION);
    assert!(value["cost_usd"].is_null());
}

#[test]
fn a_turn_without_a_report_marker_signals_only_its_end() {
    assert_eq!(
        print_turn_signals(false, TurnEnd::Succeeded),
        [ThreadSignal::TurnEnded(TurnEnd::Succeeded)]
    );
}

#[test]
fn a_report_marker_signals_reported_before_the_turn_end() {
    assert_eq!(
        print_turn_signals(true, TurnEnd::Succeeded),
        [
            ThreadSignal::Reported,
            ThreadSignal::TurnEnded(TurnEnd::Succeeded)
        ]
    );
}

#[test]
fn a_reported_print_turn_gets_no_reminder_and_no_unreported_marker() {
    let mut turns = Turns::default();
    turns.accept("task".to_string());
    let actions: Vec<Action> = print_turn_signals(true, TurnEnd::Succeeded)
        .into_iter()
        .flat_map(|signal| turns.signal(signal, false))
        .collect();
    assert!(!actions
        .iter()
        .any(|action| matches!(action, Action::Start(text) if text == REPORT_REMINDER)));
    assert!(!actions
        .iter()
        .any(|action| matches!(action, Action::MarkUnreported)));
}

fn starts(actions: &[Action]) -> Vec<&str> {
    actions
        .iter()
        .filter_map(|action| match action {
            Action::Start(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn end_turn(turns: &mut Turns, reported: bool) -> Vec<Action> {
    print_turn_signals(reported, TurnEnd::Succeeded)
        .into_iter()
        .flat_map(|signal| turns.signal(signal, false))
        .collect()
}

#[test]
fn a_worker_that_reports_in_turn_one_gets_no_turn_two() {
    let mut turns = Turns::default();
    turns.accept("task".to_string());
    assert!(starts(&end_turn(&mut turns, true)).is_empty());
}

#[test]
fn an_unreported_turn_gets_one_reminder_and_the_reminder_turn_queues_no_more() {
    let mut turns = Turns::default();
    turns.accept("task".to_string());
    assert_eq!(starts(&end_turn(&mut turns, false)), [REPORT_REMINDER]);
    let after_reminder = end_turn(&mut turns, false);
    assert!(starts(&after_reminder).is_empty());
    assert!(after_reminder
        .iter()
        .any(|action| matches!(action, Action::MarkUnreported)));
}

#[test]
fn a_reminder_turn_that_reports_queues_nothing() {
    let mut turns = Turns::default();
    turns.accept("task".to_string());
    end_turn(&mut turns, false);
    assert!(starts(&end_turn(&mut turns, true)).is_empty());
}

#[test]
fn each_person_prompt_earns_its_own_single_reminder() {
    let mut turns = Turns::default();
    turns.accept("task".to_string());
    end_turn(&mut turns, false);
    end_turn(&mut turns, false);
    assert_eq!(starts(&turns.accept("reply".to_string())), ["reply"]);
    assert_eq!(starts(&end_turn(&mut turns, false)), [REPORT_REMINDER]);
    assert!(starts(&end_turn(&mut turns, false)).is_empty());
}

#[test]
fn a_late_prompt_queued_behind_a_reminder_does_not_duplicate_it() {
    let mut turns = Turns::default();
    turns.accept("task".to_string());
    end_turn(&mut turns, false);
    turns.accept("reply".to_string());
    assert!(starts(&end_turn(&mut turns, false)).contains(&"reply"));
    assert_eq!(starts(&end_turn(&mut turns, false)), [REPORT_REMINDER]);
    assert!(starts(&end_turn(&mut turns, false)).is_empty());
}

#[test]
fn a_start_action_is_noted_with_its_size_and_whether_it_is_the_reminder() {
    assert_eq!(
        print_action_note(&Action::Start("abc".to_string())).as_deref(),
        Some("start prompt_bytes=3 reminder=false")
    );
    let reminder = print_action_note(&Action::Start(REPORT_REMINDER.to_string())).unwrap();
    assert!(reminder.ends_with("reminder=true"));
}

#[test]
fn only_unreported_and_failure_actions_are_noted_besides_start() {
    assert_eq!(
        print_action_note(&Action::MarkUnreported).as_deref(),
        Some("mark-unreported")
    );
    assert_eq!(
        print_action_note(&Action::PostFailure("boom".to_string())).as_deref(),
        Some("post-failure boom")
    );
    assert_eq!(print_action_note(&Action::Snapshot), None);
}

#[test]
fn the_end_note_names_the_exit_outcome_the_end_and_the_report_marker() {
    assert_eq!(
        print_end_note(Some(ExitOutcome::Ended), &TurnEnd::Succeeded, true),
        "end exit=Ended end=Succeeded reported=true"
    );
    assert!(print_end_note(None, &TurnEnd::Succeeded, false).contains("exit=NotRun"));
}

#[test]
fn the_spawn_note_names_the_call_and_the_chat() {
    assert_eq!(print_spawn_note(2, Some("c1")), "spawn call=2 chat=c1");
    assert_eq!(print_spawn_note(0, None), "spawn call=0 chat=-");
}

fn result_line(body: Value) -> String {
    let mut line = json!({"type":"result","subtype":"success","is_error":false,"result":"ok"});
    line.as_object_mut()
        .unwrap()
        .extend(body.as_object().unwrap().clone());
    line.to_string()
}

fn counters() -> Value {
    json!({"usage":{"inputTokens":8680,"outputTokens":36,"cacheReadTokens":6016,"cacheWriteTokens":0}})
}

#[test]
fn a_successful_result_with_usage_passes_the_print_prompt_and_yields_usage() {
    let lines = [
        json!({"type":"assistant"}).to_string(),
        result_line(counters()),
    ];
    let verified = print_verify(&lines, VARIANT);
    assert_eq!(verified.prompt.name, "print prompt");
    assert_eq!(verified.prompt.verdict, Verdict::Pass);
    assert_eq!(
        verified.usage,
        map_print_usage(&counters()["usage"], VARIANT)
    );
    assert!(verified.usage.is_some());
}

#[test]
fn a_successful_result_without_usage_passes_the_prompt_and_yields_none() {
    let verified = print_verify(&[result_line(json!({}))], VARIANT);
    assert_eq!(verified.prompt.verdict, Verdict::Pass);
    assert_eq!(verified.usage, None);
}

#[test]
fn an_error_result_fails_the_print_prompt() {
    let line = result_line(json!({"is_error":true,"result":"boom"}));
    assert_eq!(print_verify(&[line], VARIANT).prompt.verdict, Verdict::Fail);
}

#[test]
fn a_stream_without_a_result_fails_the_print_prompt() {
    let lines = [json!({"type":"assistant"}).to_string()];
    assert_eq!(print_verify(&lines, VARIANT).prompt.verdict, Verdict::Fail);
}

fn memory_lines(extra: &[&str]) -> Vec<String> {
    let result = r#"{"type":"result","subtype":"success","is_error":false,"result":"  [1]\n ","usage":{"inputTokens":10,"outputTokens":2,"cacheReadTokens":0,"cacheWriteTokens":0}}"#;
    extra
        .iter()
        .copied()
        .chain([result])
        .map(String::from)
        .collect()
}

#[test]
fn memory_print_args_run_read_only_on_the_default_model() {
    let args = memory_print_args(Path::new("/w"), print_model(None));
    assert!(
        args.windows(2).any(|pair| pair == ["--model", "auto"]),
        "{args:?}"
    );
    assert!(
        args.windows(2).any(|pair| pair == ["--workspace", "/w"]),
        "{args:?}"
    );
    assert!(args.iter().any(|arg| arg == "-p"));
    assert!(!args
        .iter()
        .any(|arg| arg == "--force" || arg == "--approve-mcps"));
}

#[test]
fn print_shot_reads_the_result_text_and_usage() {
    let shot = print_shot(&memory_lines(&[]), "auto");
    assert_eq!(shot.text.as_deref(), Some("  [1]\n "));
    assert_eq!(shot.usage.map(|usage| usage.usage.output), Some(2));
    assert!(!shot.tool_calls && shot.failed.is_none());
}

#[test]
fn a_cursor_tag_reply_takes_the_trimmed_result() {
    let shot = print_shot(&memory_lines(&[]), "auto");
    let reply = cursor_tag_reply(&shot, false).unwrap();
    assert_eq!((reply.text.as_str(), reply.exited_ok), ("[1]", true));
    assert_eq!(cursor_nap_reply(&shot).unwrap(), "[1]");
}

#[test]
fn a_cursor_reply_after_a_tool_call_or_failure_is_not_ok() {
    let tool = r#"{"type":"tool_call","subtype":"started","call_id":"c"}"#;
    let shot = print_shot(&memory_lines(&[tool]), "auto");
    let reply = cursor_tag_reply(&shot, false).unwrap();
    assert_eq!((reply.text.as_str(), reply.exited_ok), ("", false));
    assert!(cursor_nap_reply(&shot).is_err());
    let failed = r#"{"type":"result","subtype":"error","is_error":true,"result":"boom"}"#;
    let shot = print_shot(&[failed.to_string()], "auto");
    assert_eq!(cursor_tag_reply(&shot, false).unwrap_err(), "boom");
    assert_eq!(print_shot(&[], "auto"), PrintShot::default());
    assert!(cursor_tag_reply(&PrintShot::default(), true)
        .unwrap_err()
        .contains("interrupted"));
}

fn streamed(lines: &[String]) -> (Option<PrintShot>, Option<String>) {
    let mut stream = PrintStream::new("auto");
    for line in lines {
        stream.observe(line);
    }
    let (result, diagnostic) = stream.finish();
    (result.print, diagnostic)
}

#[test]
fn a_finished_print_stream_has_the_shot_and_no_diagnostic() {
    let tool = r#"{"type":"tool_call","subtype":"started","call_id":"c"}"#;
    let (shot, diagnostic) = streamed(&memory_lines(&[tool]));
    assert_eq!(shot, Some(print_shot(&memory_lines(&[tool]), "auto")));
    assert_eq!(diagnostic, None);
}

#[test]
fn a_failed_or_missing_print_result_is_a_diagnostic() {
    let failed = r#"{"type":"result","is_error":true,"result":"API Error: 529 overloaded"}"#;
    let (_, diagnostic) = streamed(&[failed.to_string()]);
    assert_eq!(diagnostic.as_deref(), Some("API Error: 529 overloaded"));
    let (shot, diagnostic) = streamed(&[]);
    assert_eq!(shot, Some(PrintShot::default()));
    assert_eq!(
        diagnostic.as_deref(),
        Some("the cursor agent sent no result")
    );
}

#[test]
fn a_print_shot_names_the_model_that_ran() {
    let model = |init: Value| {
        let shot = print_shot(&memory_lines(&[&init.to_string()]), "auto");
        shot.usage.map(|usage| usage.model)
    };
    let init = |model| json!({"type":"system","subtype":"init","session_id":"s","model":model});
    assert_eq!(model(init("Composer 2")).as_deref(), Some("Composer 2"));
    assert_eq!(model(init("  ")).as_deref(), Some("auto"));
    let unnamed = json!({"type":"system","subtype":"init","session_id":"s"});
    assert_eq!(model(unnamed).as_deref(), Some("auto"));
    let other = json!({"type":"assistant","model":"x"});
    assert_eq!(model(other).as_deref(), Some("auto"));
}

#[test]
fn memory_print_args_ask_for_the_read_only_mode() {
    let args = memory_print_args(Path::new("/w"), "auto");
    assert!(
        args.windows(2).any(|pair| pair == ["--mode", "ask"]),
        "{args:?}"
    );
}
