use super::*;

fn memory_command(
    harness: &str,
    model: &str,
    instructions: &str,
    claude: impl FnOnce() -> subprocess::Invocation,
) -> Result<TextCommand, Box<dyn std::error::Error>> {
    prepare_text_pass(
        harness,
        model,
        instructions,
        &ralph_core::chat_memory::FxSelection::default(),
        claude,
    )
}

fn retry_curator(
    context: impl Fn() -> CuratorRows,
    mut invoke: impl FnMut() -> backoff::SubprocessOutcome,
    record: impl FnMut(Vec<ralph_core::chat_memory::LedgerRow>),
    wait: impl FnMut(std::time::Duration) -> bool,
) -> backoff::SubprocessOutcome {
    let command = memory_command("claude", "", "", claude_invocation).unwrap();
    retry_text_curator(
        || run_text_once_with(&command, &context, &mut invoke),
        record,
        wait,
    )
    .outcome
}

const CURATOR_RESULT: &str = r#"{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.002,"duration_ms":900,"session_id":"s1","usage":{"input_tokens":3,"output_tokens":41},"modelUsage":{"claude-sonnet-5-5":{"inputTokens":2,"outputTokens":9,"cacheReadInputTokens":0,"cacheCreationInputTokens":0,"costUSD":0.001,"thinkingTokens":0}}}"#;

fn curator_outcome(
    line: Option<&str>,
    wrap: fn(Box<subprocess::StreamingSubprocessResult>) -> subprocess::SubprocessError,
) -> Result<subprocess::StreamingSubprocessResult, subprocess::SubprocessError> {
    let mut processor = stream_processor::StreamProcessor::new();
    if let Some(line) = line {
        processor.process_line(line);
    }
    Err(wrap(Box::new(subprocess::StreamingSubprocessResult {
        exit_code: -1,
        stderr: String::new(),
        stream_result: processor.finish(),
        request_at: None,
        cost_before: None,
        logged_before: None,
    })))
}

fn timed_out(partial: Box<subprocess::StreamingSubprocessResult>) -> subprocess::SubprocessError {
    subprocess::SubprocessError::Timeout {
        timeout_secs: 1,
        partial_result: partial,
    }
}

fn interrupted(partial: Box<subprocess::StreamingSubprocessResult>) -> subprocess::SubprocessError {
    subprocess::SubprocessError::Interrupted {
        partial_result: partial,
    }
}

fn curator_row_values(
    outcome: &Result<subprocess::StreamingSubprocessResult, subprocess::SubprocessError>,
) -> Vec<serde_json::Value> {
    let curator = CuratorRows {
        kind: ralph_core::chat_memory::CallSite::Nap,
        run: Some("run-1".into()),
        store: "/store".into(),
        at: "t".into(),
        harness: MemoryHarness::Claude,
        model: None,
    };
    subprocess::recorded(outcome)
        .map(|done| curator_rows(&curator, done))
        .unwrap_or_default()
        .iter()
        .map(|row| serde_json::to_value(row).unwrap())
        .collect()
}

fn curator_row_kinds(
    outcome: &Result<subprocess::StreamingSubprocessResult, subprocess::SubprocessError>,
) -> Vec<String> {
    curator_row_values(outcome)
        .iter()
        .map(|row| row["kind"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_timed_out_curator_call_with_a_result_gives_a_nap_and_a_subagent_row() {
    let outcome = curator_outcome(Some(CURATOR_RESULT), timed_out);
    assert_eq!(curator_row_kinds(&outcome), vec!["nap", "subagent"]);
}

#[test]
fn an_interrupted_curator_call_with_a_result_gives_a_nap_and_a_subagent_row() {
    let outcome = curator_outcome(Some(CURATOR_RESULT), interrupted);
    assert_eq!(curator_row_kinds(&outcome), vec!["nap", "subagent"]);
}

#[test]
fn a_stopped_curator_call_without_a_result_gives_no_row() {
    let outcome = curator_outcome(None, timed_out);
    assert!(curator_row_kinds(&outcome).is_empty());
}

#[test]
fn every_curator_row_carries_the_run_and_the_store() {
    let outcome = curator_outcome(Some(CURATOR_RESULT), timed_out);
    let rows = curator_row_values(&outcome);
    assert_eq!(rows.len(), 2);
    rows.iter().for_each(|row| {
        assert_eq!(row["run"], "run-1");
        assert_eq!(row["store"], "/store");
    });
    assert_eq!(rows[1]["model"], "claude-sonnet-5-5");
}

#[test]
fn codex_curator_rows_preserve_model_and_do_not_invent_cost() {
    let outcome = curator_outcome(Some(CURATOR_RESULT), timed_out);
    let done = subprocess::recorded(&outcome).unwrap();
    for model in ["gpt-5.4", "unknown-model"] {
        let rows = CuratorRows {
            kind: ralph_core::chat_memory::CallSite::Nap,
            run: None,
            store: "/store".into(),
            at: "t".into(),
            harness: MemoryHarness::Codex,
            model: Some(model.into()),
        };
        let value = serde_json::to_value(&curator_rows(&rows, done)[0]).unwrap();
        assert_eq!(value["harness"], "codex");
        assert_eq!(value["model"], model);
        assert!(value["cost_usd"].is_null());
        assert_eq!(value["per_thread_usage"], true);
    }
}

fn codex_final_text(text: &str) -> String {
    let mut stream = ralph_core::worker::ExecStream::default();
    stream.observe(
        &serde_json::json!({"type":"item.completed","item":{"type":"agent_message","text":text}})
            .to_string(),
    );
    stream.observe(r#"{"type":"turn.completed","usage":{"input_tokens":0,"cached_input_tokens":0,"output_tokens":0}}"#);
    let (result, error) = stream.finish();
    assert!(error.is_none());
    stream_processor::extract_response_text(&result.output_blocks).unwrap()
}

#[test]
fn codex_final_text_reaches_nap_merge_and_tag_parsers() {
    let nap = codex_final_text("```markdown\nA useful summary\n```");
    assert_eq!(
        ralph_core::chat_memory::nap_summary(0, Some(&nap)).unwrap(),
        "A useful summary"
    );
    let merge = codex_final_text("A merged summary #auth:1");
    let merged = ralph_core::chat_memory::nap_summary(0, Some(&merge)).unwrap();
    assert_eq!(
        ralph_core::chat_thread::check_digest(
            &merged,
            &ralph_core::chat_thread::ThreadId::parse("auth").unwrap()
        )
        .unwrap(),
        "A merged summary #auth:1"
    );
    let text = codex_final_text(r#"[{"n":1,"rule":true,"decision":false,"approval":false}]"#);
    let run = MemoryRun {
        code: 0,
        text: Some(text),
        failure: None,
    };
    let reply = memory_tag_reply(&run, true, false).unwrap();
    assert_eq!(
        ralph_core::chat_memory::parse_reply(&reply.text, &[1])
            .tagged
            .len(),
        1
    );
}

#[test]
fn malformed_codex_tag_payload_aborts_before_entry_failures() {
    for text in ["not json", "{}", "[broken"] {
        let run = MemoryRun {
            code: 0,
            text: Some(codex_final_text(text)),
            failure: None,
        };
        assert!(memory_tag_reply(&run, true, false).is_err());
        assert!(memory_tag_reply(&run, false, false).is_ok());
    }
}

#[test]
fn tag_still_validates_arrays() {
    for (text, accepted) in [
        (
            r#"[{"n":1,"rule":true,"decision":false,"approval":false}]"#,
            true,
        ),
        ("[]", true),
        ("{}", false),
        ("null", false),
        ("[broken", false),
    ] {
        let run = MemoryRun {
            code: 0,
            text: Some(codex_final_text(text)),
            failure: None,
        };
        let reply = memory_tag_reply(&run, true, false);
        assert_eq!(reply.is_ok(), accepted, "{text}");
        if text.starts_with("[{") {
            assert_eq!(
                ralph_core::chat_memory::parse_reply(&reply.unwrap().text, &[1])
                    .tagged
                    .len(),
                1
            );
        }
    }
}

#[test]
fn curator_rows_agy_has_harness_agy_and_no_cost() {
    let rows = CuratorRows {
        kind: ralph_core::chat_memory::CallSite::Nap,
        run: Some("run-1".into()),
        store: "/store".into(),
        at: "t".into(),
        harness: MemoryHarness::Agy,
        model: None,
    };
    let raw = ralph_core::worker::AgyUsage {
        total: 120,
        input: 100,
        output: 20,
        read: None,
        write: None,
        thought: None,
    };
    let built = agy_curator_rows(&rows, "gemini-3-flash", &raw);
    let value = serde_json::to_value(&built[0]).unwrap();
    assert_eq!(value["harness"], "agy");
    assert_eq!(value["model"], "gemini-3-flash");
    assert_eq!(value["input_tokens"], 100);
    assert_eq!(value["run"], "run-1");
    assert!(value["cost_usd"].is_null());
}

#[test]
fn agy_curator_rows_skip_empty_usage() {
    let rows = CuratorRows {
        kind: ralph_core::chat_memory::CallSite::Nap,
        run: None,
        store: "/store".into(),
        at: "t".into(),
        harness: MemoryHarness::Agy,
        model: None,
    };
    let raw = ralph_core::worker::AgyUsage {
        total: 0,
        input: 0,
        output: 0,
        read: None,
        write: None,
        thought: None,
    };
    assert!(agy_curator_rows(&rows, "m", &raw).is_empty());
}

#[test]
fn curator_error_marks_only_a_timeout_as_timed_out() {
    let timeout = std::time::Duration::from_secs(9);
    let timed_out = curator_error(ralph_server::OneShotError::TimedOut(timeout));
    assert!(timed_out.timed_out);
    assert_eq!(timed_out.message, "agy timed out after 9s");
    let failed = curator_error(ralph_server::OneShotError::Failed("boom".into()));
    assert!(!failed.timed_out);
    assert_eq!(failed.message, "boom");
}

fn claude_invocation() -> subprocess::Invocation {
    subprocess::Invocation {
        program: "claude",
        args: Vec::new(),
        env: Vec::new(),
        cwd: None,
    }
}

#[test]
fn five_slots_place_rules_once() {
    let rules = "unique instruction marker";
    for harness in ["claude", "codex", "agy", "cursor", "fx"] {
        let command = prepare_text_pass(
            harness,
            "model",
            rules,
            &ralph_core::chat_memory::FxSelection::default(),
            || invoke::build_tag_command("model", rules, None, None),
        )
        .unwrap();
        let prompt = command.prompt("input text");
        let args = match &command.launch {
            TextLaunch::OneShot(invocation) => invocation
                .args
                .iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            TextLaunch::Session(_) => Vec::new(),
        };
        assert_eq!(
            prompt.matches(rules).count()
                + args
                    .iter()
                    .map(|arg| arg.matches(rules).count())
                    .sum::<usize>(),
            1,
            "{harness}"
        );
        match harness {
            "claude" | "fx" => {
                let flag = if harness == "claude" {
                    "--system-prompt"
                } else {
                    "--system"
                };
                assert!(
                    args.windows(2).any(|pair| pair == [flag, rules]),
                    "{harness}: {args:?}"
                );
                assert_eq!(prompt, "input text");
            }
            _ => assert_eq!(prompt, format!("{rules}\n\ninput text"), "{harness}"),
        }
    }
}

#[test]
fn text_pass_returns_raw_text_and_partial_usage() {
    let command = prepare_text_pass(
        "claude",
        "model",
        "rules",
        &ralph_core::chat_memory::FxSelection::default(),
        claude_invocation,
    )
    .unwrap();
    let context = || test_rows(MemoryHarness::Claude);
    let mut attempts = 0;
    let reply = run_text_once_with(&command, context, || {
        attempts += 1;
        let mut processor = stream_processor::StreamProcessor::new();
        processor.process_line(
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":" raw reply "}]}}"#,
        );
        processor.process_line(CURATOR_RESULT);
        Ok(subprocess::StreamingSubprocessResult {
            exit_code: 0,
            stderr: String::new(),
            stream_result: processor.finish(),
            request_at: None,
            cost_before: None,
            logged_before: None,
        })
    })
    .unwrap();
    assert_eq!(attempts, 1);
    assert_eq!(reply.text.as_deref(), Some(" raw reply "));
    assert_eq!(reply.model, "model");
    assert_eq!(reply.rows.len(), 2);

    let mut processor = stream_processor::StreamProcessor::new();
    processor.process_line(
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":" raw reply "}]}}"#,
    );
    processor.process_line(CURATOR_RESULT);
    let done = subprocess::StreamingSubprocessResult {
        exit_code: -1,
        stderr: String::new(),
        stream_result: processor.finish(),
        request_at: None,
        cost_before: None,
        logged_before: None,
    };
    let mut done = Some(done);
    let failure = run_text_once_with(&command, context, || {
        Err(timed_out(Box::new(done.take().unwrap())))
    })
    .unwrap_err();
    assert_eq!(failure.partial.text.as_deref(), Some(" raw reply "));
    assert_eq!(failure.partial.rows.len(), 2);
}

#[test]
fn each_memory_harness_gets_its_launch_kind() {
    for (harness, program) in [
        ("claude", Some("claude")),
        ("codex", Some("codex")),
        ("agy", None),
    ] {
        let command = memory_command(harness, "m", "rules", claude_invocation).unwrap();
        let launched = match &command.launch {
            TextLaunch::OneShot(invocation) => Some(invocation.program),
            TextLaunch::Session(_) => None,
        };
        assert_eq!(launched, program, "{harness}");
        assert_eq!(command.prompt("p") == "p", harness == "claude", "{harness}");
    }
}

#[test]
fn an_unknown_memory_harness_is_refused() {
    let Err(error) = memory_command("gemini", "m", "rules", claude_invocation) else {
        panic!("gemini was accepted")
    };
    assert_eq!(
        error.to_string(),
        format!(
            "unknown memory harness \"gemini\": use {}",
            MemoryHarness::NAMES
        )
    );
}

#[test]
fn an_inherited_claude_model_launches_codex_without_a_model_flag() {
    let command = memory_command("codex", "haiku", "rules", claude_invocation).unwrap();
    let TextLaunch::OneShot(invocation) = &command.launch else {
        panic!("codex is a one-shot launch")
    };
    assert!(
        !invocation.args.iter().any(|arg| arg == "--model"),
        "{:?}",
        invocation.args
    );
}

#[test]
fn a_cursor_pass_builds_a_print_one_shot_on_the_default_model() {
    let command = memory_command("cursor", "haiku", "rules", claude_invocation).unwrap();
    let TextLaunch::OneShot(invocation) = &command.launch else {
        panic!("cursor is a one-shot launch")
    };
    assert_eq!(invocation.program, "agent");
    let args: Vec<_> = invocation
        .args
        .iter()
        .map(|arg| arg.to_string_lossy())
        .collect();
    assert!(
        args.windows(2).any(|pair| pair == ["--model", "auto"]),
        "{args:?}"
    );
    assert_eq!(command.prompt("batch"), "rules\n\nbatch");
}

#[test]
fn a_cursor_curator_row_names_cursor_and_the_pass() {
    let line = r#"{"type":"result","is_error":false,"result":"ok","usage":{"inputTokens":10,"outputTokens":2,"cacheReadTokens":0,"cacheWriteTokens":0}}"#;
    let shot = ralph_core::worker::print_shot(&[line.to_string()], "auto");
    for (kind, name) in [
        (ralph_core::chat_memory::CallSite::Nap, "nap"),
        (ralph_core::chat_memory::CallSite::Tag, "tag"),
    ] {
        let rows = CuratorRows {
            kind,
            run: Some("run-1".into()),
            store: "/store".into(),
            at: "t".into(),
            harness: MemoryHarness::Cursor,
            model: None,
        };
        let value = serde_json::to_value(&cursor_curator_rows(&rows, &shot)[0]).unwrap();
        assert_eq!(
            (&value["harness"], &value["kind"]),
            (&"cursor".into(), &name.into())
        );
        assert_eq!(value["run"], "run-1");
    }
}

#[test]
fn a_cursor_pass_that_hangs_reports_a_timeout() {
    let store = tempfile::tempdir().unwrap();
    let curator = Curator {
        kind: ralph_core::chat_memory::CallSite::Nap,
        store: store.path(),
        run: None,
        timeout: 1,
    };
    let mut command = memory_command("cursor", "haiku", "", claude_invocation).unwrap();
    command.launch = TextLaunch::OneShot(subprocess::Invocation {
        program: "sleep",
        args: vec!["30".into()],
        env: Vec::new(),
        cwd: None,
    });
    let error = run_curator_with_command("p", &curator, &command).unwrap_err();
    assert!(error.timed_out, "{}", error.message);
}

fn tagged_model(harness: &str, model: &str, lines: &[&str]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let entry = r#"{"role":"user","at":"2026-12-06T00:00:00Z","text":"hello"}"#;
    std::fs::write(dir.path().join("log.jsonl"), format!("{entry}\n")).unwrap();
    let tags = dir.path().join("tags.jsonl");
    std::fs::write(&tags, "{\"v\":1,\"start\":0,\"at\":\"t\"}\n").unwrap();
    let curator = Curator {
        kind: ralph_core::chat_memory::CallSite::Tag,
        store: dir.path(),
        run: None,
        timeout: 30,
    };
    let mut command = memory_command(harness, model, "", claude_invocation).unwrap();
    command.launch = TextLaunch::OneShot(subprocess::Invocation {
        program: "printf",
        args: std::iter::once("%s\\n")
            .chain(lines.iter().copied())
            .map(Into::into)
            .collect(),
        env: Vec::new(),
        cwd: None,
    });
    let store = chat::tag_store::TagStore::new(dir.path().to_path_buf());
    while run_tag_pass(&store, &command, &curator).unwrap() == chat::tag_store::Pass::Busy {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let text = std::fs::read_to_string(&tags).unwrap();
    let row: serde_json::Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    assert_eq!(row["rule"], true, "{text}");
    row["model"].as_str().unwrap().to_string()
}

const CURSOR_TAGS: &str = r#"{"type":"result","is_error":false,"result":"[{\"n\":0,\"rule\":true,\"decision\":false,\"approval\":false}]"}"#;

#[test]
fn a_cursor_tag_names_the_model_of_the_init_line() {
    let init = r#"{"type":"system","subtype":"init","session_id":"s1","model":"ran-model"}"#;
    assert_eq!(
        tagged_model("cursor", "asked", &[init, CURSOR_TAGS]),
        "ran-model"
    );
}

#[test]
fn a_cursor_tag_with_no_reported_model_names_the_requested_one() {
    assert_eq!(tagged_model("cursor", "asked", &[CURSOR_TAGS]), "asked");
}

#[test]
fn a_cursor_tag_never_names_the_inherited_claude_model() {
    assert_eq!(
        tagged_model("cursor", "claude-haiku-5-5", &[CURSOR_TAGS]),
        "cursor default"
    );
}

#[test]
fn a_claude_tag_names_the_model_of_the_init_line() {
    let init = r#"{"type":"system","subtype":"init","session_id":"s1","model":"claude-ran"}"#;
    let reply = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"[{\"n\":0,\"rule\":true,\"decision\":false,\"approval\":false}]"}]}}"#;
    assert_eq!(
        tagged_model("claude", "haiku", &[init, reply]),
        "claude-ran"
    );
    assert_eq!(tagged_model("claude", "haiku", &[reply]), "haiku");
}

const OUTAGE: &str = "API Error: 529 overloaded";

fn test_rows(harness: MemoryHarness) -> CuratorRows {
    CuratorRows {
        kind: ralph_core::chat_memory::CallSite::Nap,
        run: None,
        store: "/store".into(),
        at: "t".into(),
        harness,
        model: None,
    }
}

fn curator_try(exit_code: i32, line: Option<&str>) -> backoff::SubprocessOutcome {
    let mut processor = stream_processor::StreamProcessor::new();
    if let Some(line) = line {
        processor.process_line(line);
    }
    Ok(subprocess::StreamingSubprocessResult {
        exit_code,
        stderr: if exit_code == 0 { "" } else { OUTAGE }.into(),
        stream_result: processor.finish(),
        request_at: None,
        cost_before: None,
        logged_before: None,
    })
}

fn retried_curator_rows(failed_line: Option<&str>) -> usize {
    let good = r#"{"type":"result","usage":{"input_tokens":3,"output_tokens":41}}"#;
    let mut tries = vec![curator_try(1, failed_line), curator_try(0, Some(good))].into_iter();
    let mut rows = 0;
    retry_curator(
        || test_rows(MemoryHarness::Claude),
        || tries.next().expect("scripted try"),
        |written| rows += written.len(),
        |_| true,
    )
    .expect("the retry succeeds");
    rows
}

#[test]
fn curator_still_retries() {
    let mut attempts = 0;
    let mut waits = 0;
    let result = retry_curator(
        || test_rows(MemoryHarness::Claude),
        || {
            attempts += 1;
            if attempts == 1 {
                curator_try(1, None)
            } else {
                curator_try(0, Some(CURATOR_RESULT))
            }
        },
        |_| {},
        |_| {
            waits += 1;
            true
        },
    )
    .unwrap();
    assert_eq!(result.exit_code, 0);
    assert_eq!(attempts, 2);
    assert_eq!(waits, 1);
}

#[test]
fn a_curator_try_that_failed_in_an_outage_keeps_its_row() {
    let failed = r#"{"type":"result","usage":{"input_tokens":5,"output_tokens":1}}"#;
    assert_eq!(retried_curator_rows(Some(failed)), 2);
}

#[test]
fn a_failed_curator_try_without_usage_writes_no_row() {
    assert_eq!(retried_curator_rows(None), 1);
}

#[test]
fn a_retried_agy_pass_writes_one_row_per_try() {
    let shot = |text: &str| {
        Ok(ralph_server::AcpOneShot {
            text: text.into(),
            tool_calls: Vec::new(),
            usage: Some(ralph_core::worker::AgyUsage {
                total: 120,
                input: 100,
                output: 20,
                read: None,
                write: None,
                thought: None,
            }),
            stop_reason: "end_turn".into(),
            model: "gemini-3-flash".into(),
        })
    };
    let mut shots = vec![shot(OUTAGE), shot("ok")].into_iter();
    let mut rows = 0;
    let reply = retry_agy_curator(
        || test_rows(MemoryHarness::Agy),
        || shots.next().expect("scripted shot"),
        |shot| {
            (shot.text == "ok")
                .then(|| shot.text.clone())
                .ok_or_else(|| shot.text.clone())
        },
        |written| rows += written.len(),
        |_| true,
    );
    assert_eq!(reply.ok().as_deref(), Some("ok"));
    assert_eq!(rows, 2);
}

const FX_TAGS: &str = r#"{"final_output":"[{\"n\":0,\"rule\":true,\"decision\":false,\"approval\":false}]","exit_code":0,"model":"gemini-4-hydrogen","tool_calls":[],"usage":{"input_tokens":50,"output_tokens":10}}"#;
const FX_TAGS_NO_MODEL: &str = r#"{"final_output":"[{\"n\":0,\"rule\":true,\"decision\":false,\"approval\":false}]","exit_code":0,"model":"","tool_calls":[]}"#;

#[test]
fn fx_nap_merge_and_tag_passes_record_usage_and_handle_timeout() {
    let command = memory_command("fx", "gemini-4-hydrogen", "rules", claude_invocation).unwrap();
    let TextLaunch::OneShot(invocation) = &command.launch else {
        panic!("fx is a one-shot launch")
    };
    assert_eq!(invocation.program, "fx");
    assert!(invocation.env.is_empty());
    assert!(invocation.cwd.is_some());
    assert_eq!(command.prompt("batch"), "batch");

    let merge = memory_command("fx", "haiku", "", claude_invocation).unwrap();
    let TextLaunch::OneShot(merge_inv) = &merge.launch else {
        panic!("fx merge is a one-shot launch")
    };
    let merge_args: Vec<_> = merge_inv
        .args
        .iter()
        .map(|arg| arg.to_string_lossy())
        .collect();
    assert!(merge_args
        .windows(2)
        .any(|w| w == ["--system", ralph_core::chat_memory::MERGE_SYSTEM]));

    let store = tempfile::tempdir().unwrap();
    let curator = Curator {
        kind: ralph_core::chat_memory::CallSite::Nap,
        store: store.path(),
        run: Some("run-1".into()),
        timeout: 1,
    };
    let mut ok_cmd = memory_command("fx", "gemini-4-hydrogen", "rules", claude_invocation).unwrap();
    ok_cmd.launch = TextLaunch::OneShot(subprocess::Invocation {
        program: "printf",
        args: vec![
            "%s\\n".into(),
            r#"{"final_output":"```markdown\nClean summary\n```","exit_code":0,"model":"gemini-4-hydrogen","tool_calls":[],"usage":{"input_tokens":120,"output_tokens":15}}"#.into(),
        ],
        env: Vec::new(),
        cwd: None,
    });
    assert_eq!(
        run_curator_with_command("p", &curator, &ok_cmd).unwrap(),
        "Clean summary"
    );

    let mut hang_cmd = memory_command("fx", "haiku", "", claude_invocation).unwrap();
    hang_cmd.launch = TextLaunch::OneShot(subprocess::Invocation {
        program: "sleep",
        args: vec!["30".into()],
        env: Vec::new(),
        cwd: None,
    });
    let error = run_curator_with_command("p", &curator, &hang_cmd).unwrap_err();
    assert!(error.timed_out, "{}", error.message);

    assert_eq!(tagged_model("fx", "asked", &[FX_TAGS]), "gemini-4-hydrogen");
    assert_eq!(tagged_model("fx", "asked", &[FX_TAGS_NO_MODEL]), "asked");
    assert_eq!(
        tagged_model("fx", "claude-haiku-5-5", &[FX_TAGS_NO_MODEL]),
        "fx default"
    );

    let shot = ralph_core::chat_memory::decode_fx_json(FX_TAGS, None);
    let rows = CuratorRows {
        kind: ralph_core::chat_memory::CallSite::Merge,
        run: Some("run-1".into()),
        store: "/store".into(),
        at: "t".into(),
        harness: MemoryHarness::Fx,
        model: None,
    };
    let val = serde_json::to_value(&fx_curator_rows(&rows, &shot)[0]).unwrap();
    assert_eq!(
        (&val["harness"], &val["kind"], &val["cost_usd"], &val["run"]),
        (
            &"fx".into(),
            &"merge".into(),
            &serde_json::Value::Null,
            &"run-1".into()
        )
    );
}
