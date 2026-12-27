use super::TourError;
use crate::memory_pass::text::{self, CuratorRows, TextAttempt, TextCommand};
use ralph_core::cancel::CancelToken;
use ralph_core::chat_memory::{CallSite, LedgerRow};
use ralph_core::wire::price::PriceOverride;
use ralph_core::wire::provider::{provider, ProviderId};
use ralph_core::wire::view::Pricing;
use ralph_core::worker::WorkerId;
use ralph_server::config::AppConfig;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub(crate) struct Writer {
    command: TextCommand,
    worker: WorkerId,
    store: String,
    prices: BTreeMap<String, PriceOverride>,
    ledger: PathBuf,
}

pub(crate) struct Identity {
    pub(crate) harness: &'static str,
    pub(crate) model: String,
    pub(crate) tools: bool,
}

pub(crate) fn waiting_line(harness: &str, model: &str, tools: bool) -> String {
    let tools = if tools {
        " Tools may be available."
    } else {
        ""
    };
    format!("Writing tour with {harness} · {model}…{tools}")
}

impl Writer {
    pub(crate) fn prepare(store: &Path, worker: &WorkerId) -> Result<Self, String> {
        let layer = ralph_core::chat_thread::config_root(store).join("config.toml");
        let config = AppConfig::load_layers(&ralph_server::config::config_path(), Some(&layer))
            .map_err(|error| error.to_string())?;
        let mut writer = Self::from_config(&config, worker)?;
        writer.store = ralph_server::workers::usage_store(store);
        Ok(writer)
    }

    pub(crate) fn from_config(config: &AppConfig, worker: &WorkerId) -> Result<Self, String> {
        let diff = |message| format!("{message}. Use /diff worker {worker} or set tour.harness.");
        let selection = config
            .tour_selection()
            .map_err(|error| diff(error.to_string()))?;
        let command = text::prepare_tour_text_pass(&selection, config.claude.config_dir.as_deref())
            .map_err(diff)?;
        Ok(Self {
            command,
            worker: worker.clone(),
            store: String::new(),
            prices: config.wire.prices.clone(),
            ledger: ralph_server::config::ledger_path(
                config.usage.ledger.as_deref(),
                &ralph_server::config::config_dir(),
            ),
        })
    }

    pub(crate) fn command(&self) -> &TextCommand {
        &self.command
    }

    pub(crate) fn identity(&self) -> Identity {
        let command = self.command();
        Identity {
            harness: command.harness.caps().harness,
            model: command.harness.ran_model(None, command.model.as_deref()),
            tools: !command.harness.text_policy().all_tools_disabled,
        }
    }

    pub(crate) fn waiting(&self) -> String {
        let identity = self.identity();
        waiting_line(identity.harness, &identity.model, identity.tools)
    }

    pub(crate) fn write_until(
        self,
        prompt: &str,
        cancel: &CancelToken,
        invoke: impl FnOnce(&TextCommand, &str, &CancelToken) -> TextAttempt,
    ) -> (Result<String, TourError>, String) {
        let ledger = self.ledger.clone();
        let (reply, cost) = self.write_with(
            prompt,
            |command, input| invoke(command, input, cancel),
            |rows| {
                ralph_server::warn::warn_if_err(
                    ralph_server::ledger::record_all(&ledger, rows),
                    "Failed to record tour usage",
                );
            },
        );
        (reply.map_err(TourError::Failed), cost)
    }

    pub(crate) fn write_with(
        self,
        prompt: &str,
        invoke: impl FnOnce(&TextCommand, &str) -> TextAttempt,
        record: impl FnOnce(Vec<LedgerRow>),
    ) -> (Result<String, String>, String) {
        let harness = self.command.harness.caps().harness;
        let requested = self
            .command
            .harness
            .ran_model(None, self.command.model.as_deref());
        if let Err(error) = super::source::check_prompt_size(prompt, &self.worker) {
            return (
                Err(error),
                LedgerRow::tour_cost_line(harness, &requested, &requested, &[], None),
            );
        }
        let context = CuratorRows {
            kind: CallSite::Tour {
                worker_id: self.worker.clone(),
            },
            run: None,
            store: self.store,
            at: chrono::Utc::now().to_rfc3339(),
            harness: self.command.harness,
            model: self.command.model.clone(),
        };
        let report = text::finish_tour_text(&self.command, context, invoke(&self.command, prompt));
        let provider = provider(ProviderId::Anthropic);
        let pricing = Pricing {
            provider: provider.as_ref(),
            overrides: &self.prices,
        };
        let rows: Vec<_> = report
            .rows
            .into_iter()
            .map(|row| {
                let row = row.with_model(&report.model);
                if row.cost_usd().is_some() {
                    row
                } else {
                    row.with_list_price(&pricing)
                }
            })
            .collect();
        let cost = LedgerRow::tour_cost_line(
            harness,
            &requested,
            &report.model,
            &rows,
            report.native_cost,
        );
        if !rows.is_empty() {
            record(rows);
        }
        let reply = report.reply.and_then(|text| {
            if text.len() > 64 * 1024 { return Err("writer output exceeds 64 KiB".into()); }
            if text.trim().is_empty() { return Err("writer returned no text".into()); }
            Ok(text)
        }).map_err(|error| format!("Tour writer {harness} failed: {error}. A charge may apply. Use /diff worker {}.", self.worker));
        (reply, cost)
    }
}

#[cfg(test)]
mod tests {
    use super::Writer as TourWriter;
    use crate::memory_pass::text::{TextAttempt, TextLaunch};
    use crate::stream_processor;
    use ralph_server::subprocess;

    fn timed_out(
        partial: Box<subprocess::StreamingSubprocessResult>,
    ) -> subprocess::SubprocessError {
        subprocess::SubprocessError::Timeout {
            timeout_secs: 120,
            partial_result: partial,
        }
    }

    const TOUR_MODEL: &str = "tour-unpriced-model-2026";
    const TOUR_HARNESSES: [&str; 5] = ["claude", "codex", "agy", "cursor", "fx"];

    fn tour_config(text: &str) -> ralph_server::config::AppConfig {
        let (config, unknown) =
            ralph_server::config::AppConfig::parse_reporting_unknown(text, "tour-test")
                .expect("the tour configuration must leave chat usable");
        assert!(unknown.is_empty(), "{unknown:?}");
        config
    }

    fn tour_worker() -> ralph_core::worker::WorkerId {
        ralph_core::worker::WorkerId::parse("pricing-worker").unwrap()
    }

    fn tour_writer(harness: &str) -> TourWriter {
        let config = tour_config(&format!(
            "[tour]\nharness = '{harness}'\nmodel = '{TOUR_MODEL}'"
        ));
        TourWriter::from_config(&config, &tour_worker()).unwrap()
    }

    fn tour_native_attempt(harness: &str, tools: bool) -> TextAttempt {
        if harness == "agy" {
            return TextAttempt::Session(Ok(ralph_server::AcpOneShot {
                text: " raw story ".into(),
                tool_calls: if tools {
                    vec!["read_file".into()]
                } else {
                    Vec::new()
                },
                usage: Some(ralph_core::worker::AgyUsage {
                    total: 120,
                    input: 100,
                    output: 20,
                    read: None,
                    write: None,
                    thought: None,
                }),
                stop_reason: "end_turn".into(),
                model: TOUR_MODEL.into(),
            }));
        }
        let stream_result = if harness == "claude" {
            let mut processor = stream_processor::StreamProcessor::with_options(false, true);
            processor.process_line(
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":" raw story "}]}}"#,
        );
            if tools {
                processor.process_line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"read-1","name":"Read","input":{"file_path":"private.txt"}}]}}"#);
            }
            processor.process_line(r#"{"type":"result","subtype":"success","is_error":false,"usage":{"input_tokens":100,"output_tokens":20}}"#);
            processor.finish()
        } else {
            use ralph_core::worker::{ExecStream, OneShotStream, PrintStream};
            let mut stream = match harness {
                "codex" => OneShotStream::Codex(Box::<ExecStream>::default()),
                "cursor" => OneShotStream::Cursor(PrintStream::new(TOUR_MODEL)),
                "fx" => OneShotStream::Fx(ralph_core::chat_memory::FxStream::new(None)),
                _ => panic!("unsupported fixture harness"),
            };
            match harness {
            "codex" => {
                if tools {
                    stream.observe(r#"{"type":"item.completed","item":{"id":"read-1","type":"command_execution","command":"cat private.txt","aggregated_output":"","exit_code":0,"status":"completed"}}"#);
                }
                stream.observe(r#"{"type":"item.completed","item":{"type":"agent_message","text":" raw story "}}"#);
                stream.observe(r#"{"type":"turn.completed","usage":{"input_tokens":100,"cached_input_tokens":0,"output_tokens":20}}"#);
            }
            "cursor" => {
                if tools {
                    stream.observe(r#"{"type":"tool_call","subtype":"started","call_id":"read-1","tool_call":{"readToolCall":{"args":{"path":"private.txt"}}}}"#);
                }
                stream.observe(r#"{"type":"result","is_error":false,"result":" raw story ","usage":{"inputTokens":100,"outputTokens":20,"cacheReadTokens":0,"cacheWriteTokens":0}}"#);
            }
            "fx" => stream.observe(&serde_json::json!({
                "final_output": " raw story ", "exit_code": 0, "model": TOUR_MODEL,
                "tool_calls": if tools { vec![serde_json::json!({"name":"read_file"})] } else { Vec::new() },
                "usage": {"input_tokens":100,"output_tokens":20}
            }).to_string()),
            _ => unreachable!(),
        }
            stream.finish().0
        };
        TextAttempt::Process(Box::new(Ok(subprocess::StreamingSubprocessResult {
            exit_code: 0,
            stderr: String::new(),
            stream_result,
            request_at: None,
            cost_before: None,
            logged_before: None,
        })))
    }

    #[test]
    fn unset_tour_follows_chat() {
        for harness in ["claude", "agy", "fx"] {
            let config = tour_config(&format!("[chat]\nharness = '{harness}'"));
            assert_eq!(
                config.tour_selection().unwrap().harness.caps().harness,
                harness
            );
            let writer = TourWriter::from_config(&config, &tour_worker()).unwrap();
            assert_eq!(writer.command().harness.caps().harness, harness);
        }
    }

    #[test]
    fn explicit_model_reaches_each_slot_unchanged() {
        for harness in TOUR_HARNESSES {
            let config = tour_config(&format!("[tour]\nharness = '{harness}'\nmodel = 'haiku'"));
            let writer = TourWriter::from_config(&config, &tour_worker()).unwrap();
            assert_eq!(
                writer.command().model.as_deref(),
                Some("haiku"),
                "{harness}"
            );
            match &writer.command().launch {
                TextLaunch::OneShot(invocation) => {
                    let args: Vec<_> = invocation
                        .args
                        .iter()
                        .map(|arg| arg.to_string_lossy())
                        .collect();
                    assert!(
                        args.windows(2).any(|pair| pair == ["--model", "haiku"]),
                        "{harness}: {args:?}"
                    );
                }
                TextLaunch::Session(session) => assert_eq!(session.model.as_deref(), Some("haiku")),
            }
        }
    }

    #[test]
    fn unset_model_uses_selected_config_or_default() {
        for (harness, text, expected) in [
            (
                "claude",
                "[chat.claude]\nmodel = 'chat-claude'\n[claude]\nmodel = 'base-claude'",
                "chat-claude",
            ),
            ("claude", "[claude]\nmodel = 'base-claude'", "base-claude"),
            (
                "agy",
                "[chat.agy]\nmodel = 'chat-agy'\n[agy]\nmodel = 'base-agy'",
                "chat-agy",
            ),
            ("agy", "[agy]\nmodel = 'base-agy'", "base-agy"),
            ("codex", "[codex]\nmodel = 'base-codex'", "base-codex"),
            ("cursor", "[cursor]\nmodel = 'base-cursor'", "base-cursor"),
            ("fx", "[chat.fx]\nmodel = 'chat-fx'", "chat-fx"),
        ] {
            let config = tour_config(&format!("{text}\n[tour]\nharness = '{harness}'"));
            assert_eq!(
                config.tour_selection().unwrap().model.as_deref(),
                Some(expected),
                "{harness}"
            );
        }
        for harness in ["claude", "codex", "agy", "cursor"] {
            let config = tour_config(&format!("[tour]\nharness = '{harness}'"));
            assert_eq!(config.tour_selection().unwrap().model, None, "{harness}");
            let writer = TourWriter::from_config(&config, &tour_worker()).unwrap();
            if let TextLaunch::OneShot(invocation) = &writer.command().launch {
                let args: Vec<_> = invocation
                    .args
                    .iter()
                    .map(|arg| arg.to_string_lossy())
                    .collect();
                if harness == "cursor" {
                    assert!(args.windows(2).any(|pair| pair == ["--model", "auto"]));
                } else {
                    assert!(!args.iter().any(|arg| arg == "--model"));
                }
            }
            assert!(
                writer.waiting().contains(&format!("{harness} default")) || harness == "cursor"
            );
        }
    }

    #[test]
    fn fx_options_are_typed() {
        let config = tour_config("[chat.fx]\nprovider = 'chat-provider'\nmodel = 'chat-model'\neffort = 'low'\n[tour]\nharness = 'fx'\nprovider = 'tour-provider'\nmodel = 'tour-model'\neffort = 'high'");
        let selection = config.tour_selection().unwrap();
        let provider: &ralph_core::chat_memory::FxProvider =
            selection.fx.provider.as_ref().unwrap();
        let model: &ralph_core::chat_memory::FxModel = selection.fx.model.as_ref().unwrap();
        let effort: &ralph_core::chat_memory::FxEffort = selection.fx.effort.as_ref().unwrap();
        assert_eq!(
            (provider.as_str(), model.as_str(), effort.as_str()),
            ("tour-provider", "tour-model", "high")
        );
        let inherited = tour_config("[chat.fx]\nprovider = 'chat-provider'\nmodel = 'chat-model'\neffort = 'low'\n[tour]\nharness = 'fx'").tour_selection().unwrap();
        assert_eq!(inherited.fx.provider.unwrap().as_str(), "chat-provider");
        assert_eq!(inherited.fx.model.unwrap().as_str(), "chat-model");
        assert_eq!(inherited.fx.effort.unwrap().as_str(), "low");
        for raw in ["provider = '--exec'", "effort = 'two words'", "model = ''"] {
            let config = tour_config(&format!("[tour]\nharness = 'fx'\n{raw}"));
            assert!(config.tour_selection().is_err(), "{raw}");
        }
        let config = tour_config("[tour]\nharness = 'codex'\nprovider = 'google'");
        assert!(config
            .tour_selection()
            .err()
            .unwrap()
            .to_string()
            .contains("fx"));
    }

    #[test]
    fn unknown_harness_keeps_chat_alive() {
        for setting in [
            "harness = 'codxe'",
            "harness = 'claude'\nmodel = '--dangerous'",
        ] {
            let config = tour_config(&format!("[chat]\nharness = 'claude'\n[tour]\n{setting}"));
            assert_eq!(config.chat.harness.as_str(), "claude");
            let error = TourWriter::from_config(&config, &tour_worker())
                .err()
                .expect("invalid tour only");
            assert!(error.contains("tour"), "{error}");
        }
    }

    #[test]
    fn opencode_offers_diff_without_spend() {
        let config = tour_config("[tour]\nharness = 'opencode'");
        let error = TourWriter::from_config(&config, &tour_worker())
            .err()
            .expect("no text slot");
        assert!(error.contains("opencode cannot write tours yet"), "{error}");
        assert!(error.contains("/diff worker pricing-worker"), "{error}");
    }

    #[test]
    fn unproven_tool_shutdown_warns_while_waiting() {
        for harness in TOUR_HARNESSES {
            let writer = tour_writer(harness);
            let waiting = writer.waiting();
            assert!(
                waiting.contains(&format!("Writing tour with {harness}")),
                "{waiting}"
            );
            assert!(waiting.contains(TOUR_MODEL), "{waiting}");
            assert!(waiting.contains("Tools may be available."), "{waiting}");
        }
    }

    #[test]
    fn tool_event_rejects_without_retry() {
        for harness in TOUR_HARNESSES {
            let mut calls = 0;
            let (reply, cost) = tour_writer(harness).write_with(
                "prompt",
                |command, prompt| {
                    calls += 1;
                    assert_eq!(command.harness.caps().harness, harness);
                    assert_eq!(prompt, "prompt");
                    tour_native_attempt(harness, true)
                },
                |_| {},
            );
            assert_eq!(calls, 1, "{harness}");
            assert!(
                reply.err().unwrap().to_lowercase().contains("tool"),
                "{harness}"
            );
            assert!(cost.contains(harness), "{cost}");
        }
    }

    #[test]
    fn timeout_never_retries_process_or_acp() {
        for harness in ["claude", "agy"] {
            let mut calls = 0;
            let mut rows = Vec::new();
            let (reply, cost) = tour_writer(harness).write_with(
                "prompt",
                |_, _| {
                    calls += 1;
                    match tour_native_attempt(harness, false) {
                        TextAttempt::Process(outcome) => match *outcome {
                            Ok(done) => {
                                TextAttempt::Process(Box::new(Err(timed_out(Box::new(done)))))
                            }
                            Err(_) => unreachable!(),
                        },
                        TextAttempt::Session(_) => {
                            TextAttempt::Session(Err(ralph_server::OneShotError::TimedOut(
                                std::time::Duration::from_secs(120),
                            )))
                        }
                    }
                },
                |written| rows.extend(written),
            );
            assert_eq!(calls, 1);
            let error = reply.err().unwrap();
            assert!(error.contains("timed out"), "{error}");
            assert!(cost.contains(harness), "{cost}");
            assert_eq!(rows.len(), usize::from(harness == "claude"));
        }
    }

    #[test]
    fn writer_cwd_is_private_and_env_empty() {
        use std::os::unix::fs::PermissionsExt;
        for harness in TOUR_HARNESSES {
            let writer = tour_writer(harness);
            let cwd = match &writer.command().launch {
                TextLaunch::OneShot(invocation) => {
                    assert!(invocation.env.is_empty(), "{harness}");
                    invocation
                        .cwd
                        .as_deref()
                        .expect("private cwd for every writer")
                }
                TextLaunch::Session(session) => session.workdir.path(),
            };
            assert_eq!(
                std::fs::metadata(cwd).unwrap().permissions().mode() & 0o777,
                0o700,
                "{harness}"
            );
            assert_eq!(std::fs::read_dir(cwd).unwrap().count(), 0, "{harness}");
            assert_ne!(cwd, std::env::current_dir().unwrap());
        }
        let config = tour_config(
            "[claude]\nconfig_dir = '/private/alternate-claude'\n[tour]\nharness = 'claude'",
        );
        let error = TourWriter::from_config(&config, &tour_worker())
            .err()
            .expect("cannot isolate without environment overrides");
        assert!(error.to_lowercase().contains("environment"), "{error}");
    }

    #[test]
    fn unpriced_tour_names_writer_and_tokens() {
        for harness in TOUR_HARNESSES {
            let (reply, cost) = tour_writer(harness).write_with(
                "prompt",
                |_, _| tour_native_attempt(harness, false),
                |_| {},
            );
            assert_eq!(reply.unwrap().trim(), "raw story", "{harness}");
            for expected in [harness, TOUR_MODEL, "100 in", "20 out", "no price"] {
                assert!(cost.contains(expected), "{cost}");
            }
            assert!(!cost.contains("$0"), "{cost}");
        }
    }

    #[test]
    fn only_a_cancelled_local_writer_error_becomes_cancelled(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use crate::chat::tour::{local_reply, TourError};
        let dir = tempfile::tempdir()?;
        let config = tour_config(&format!(
            "[tour]\nharness = 'claude'\nmodel = '{TOUR_MODEL}'\n[usage]\nledger = '{}'",
            dir.path().join("ledger.jsonl").display()
        ));
        for (stopped, rejected) in [(false, true), (true, false), (true, true)] {
            let writer = TourWriter::from_config(&config, &tour_worker())?;
            let cancel = ralph_core::cancel::CancelToken::default();
            let sent = writer.write_until("prompt", &cancel, |_, _, token| {
                if stopped {
                    token.cancel();
                }
                tour_native_attempt("claude", rejected)
            });
            assert_eq!(sent.0.is_err(), rejected);
            let (reply, cost) = local_reply(&cancel, sent);
            assert_eq!(cost.matches("100 in").count(), 1);
            match (stopped, rejected) {
                (true, true) => assert!(matches!(reply, Err(TourError::Cancelled)), "{reply:?}"),
                (_, true) => assert!(matches!(reply, Err(TourError::Failed(_)))),
                (_, false) => assert_eq!(reply?.trim(), "raw story"),
            }
        }
        Ok(())
    }

    #[test]
    fn a_cancel_leaves_a_finished_reply_for_the_caller_to_judge() {
        let dir = tempfile::tempdir().unwrap();
        let config = tour_config(&format!(
            "[tour]\nharness = 'claude'\nmodel = '{TOUR_MODEL}'\n[usage]\nledger = '{}'",
            dir.path().join("ledger.jsonl").display()
        ));
        let writer = TourWriter::from_config(&config, &tour_worker()).unwrap();
        let cancel = ralph_core::cancel::CancelToken::default();
        let (reply, cost) = writer.write_until("prompt", &cancel, |_, _, cancel| {
            cancel.cancel();
            tour_native_attempt("claude", false)
        });
        assert_eq!(reply.unwrap().trim(), "raw story");
        assert!(cost.contains("100 in"), "{cost}");
    }

    #[test]
    fn rejected_tour_bills_once() {
        for harness in TOUR_HARNESSES {
            let mut writes = 0;
            let mut rows = Vec::new();
            let (reply, cost) = tour_writer(harness).write_with(
                "prompt",
                |_, _| tour_native_attempt(harness, true),
                |written| {
                    writes += 1;
                    rows.extend(written);
                },
            );
            assert!(reply.is_err(), "{harness}");
            assert_eq!(writes, 1, "{harness}");
            assert_eq!(rows.len(), 1, "{harness}");
            let row = serde_json::to_value(&rows[0]).unwrap();
            assert_eq!(row["kind"], "tour");
            assert_eq!(row["worker_id"], "pricing-worker");
            assert_eq!(row["harness"], harness);
            assert_eq!(row["input_tokens"], 100);
            assert_eq!(row["output_tokens"], 20);
            assert!(cost.contains("no price"), "{cost}");
        }
    }
}

#[cfg(all(test, unix))]
#[path = "writer_interrupt_test.rs"]
mod writer_interrupt_test;
