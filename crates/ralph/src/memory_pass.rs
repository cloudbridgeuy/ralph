use crate::cli::{ChatNapArgs, ChatTagArgs};
use crate::{chat, highlight, signal, stream_processor, turn_sink};
use ralph_core::chat_backend::{MemoryHarness, CLAUDE};
use ralph_server::backoff;
use ralph_server::invoke;
use ralph_server::subprocess;
use ralph_server::warn::warn_if_err;
use std::io::IsTerminal;

pub(crate) fn execute_chat_nap(args: ChatNapArgs) -> Result<(), Box<dyn std::error::Error>> {
    ralph_server::config::set_store_layer(&args.store);
    let curator = Curator {
        kind: ralph_core::chat_memory::CallSite::Nap,
        store: &args.store,
        run: args.run.clone(),
        timeout: args.timeout,
    };
    let Some(command) = curator_command(&curator)? else {
        return Ok(());
    };
    let store = ralph_server::chat::memory::Store::new(args.store.clone());
    store.nap(args.run.as_deref(), |prompt| {
        run_curator_with_command(prompt, &curator, &command)
    })?;
    Ok(())
}

pub(crate) fn execute_chat_tag(args: ChatTagArgs) -> Result<(), Box<dyn std::error::Error>> {
    ralph_server::config::set_store_layer(&args.store);
    let store = chat::tag_store::TagStore::new(args.store.clone());
    let (loaded, notices) = ralph_server::config::AppConfig::load_with_notices();
    let store_failed = notices
        .iter()
        .any(ralph_server::config::Notice::is_store_fallback);
    match ralph_core::chat_memory::tag_plan(
        loaded.as_ref().map(|c| c.chat.tag_entries),
        store_failed,
        loaded
            .as_ref()
            .map_or(ralph_core::chat_backend::MemorySlot::Unknown, |c| {
                ralph_core::chat_backend::memory_slot(c.tag_harness())
            }),
    ) {
        ralph_core::chat_memory::TagPlan::Run => {}
        ralph_core::chat_memory::TagPlan::SkipAhead => {
            store.skip_ahead(&timestamp)?;
            return Ok(());
        }
        ralph_core::chat_memory::TagPlan::Skip => return Ok(()),
    }
    let config = loaded.map_err(|e| e.to_string())?;
    let curator = Curator {
        kind: ralph_core::chat_memory::CallSite::Tag,
        store: &args.store,
        run: args.run.clone(),
        timeout: args.timeout,
    };
    let fx = config.fx_tag_selection()?;
    let command = memory_command_with_fx(
        config.tag_harness(),
        &config.tag.model,
        ralph_core::chat_memory::TAG_PROMPT,
        &fx,
        || {
            invoke::build_tag_command(
                &config.tag.model,
                ralph_core::chat_memory::TAG_PROMPT,
                dirs::home_dir().as_deref(),
                config.claude.config_dir.as_deref(),
            )
        },
    )?;
    let pass = run_tag_pass(&store, &command, &curator)?;
    if let chat::tag_store::Pass::Done(report) = pass {
        if report.failed > 0 {
            ralph_server::warn::warn(format!(
                "chat tagging could not tag {} entries this pass",
                report.failed
            ));
        }
    }
    Ok(())
}

fn timestamp() -> String {
    chrono::Utc::now().to_rfc3339()
}

fn run_tag_pass(
    store: &chat::tag_store::TagStore,
    command: &MemoryCommand,
    curator: &Curator,
) -> std::io::Result<chat::tag_store::Pass> {
    let reported = std::cell::RefCell::new(None);
    store.run_pass(
        &|| {
            command
                .harness
                .ran_model(reported.borrow().as_deref(), command.model.as_deref())
        },
        &timestamp,
        &mut |batch| {
            let (reply, model) = tag_call(command, batch, curator)?;
            reported.replace(model);
            Ok(reply)
        },
    )
}

type ModelReply = (ralph_core::chat_memory::CallReply, Option<String>);

fn tag_call(command: &MemoryCommand, batch: &str, curator: &Curator) -> Result<ModelReply, String> {
    match &command.launch {
        MemoryLaunch::OneShot(invocation) if command.harness == MemoryHarness::Cursor => {
            run_cursor_pass(command, invocation, batch, curator, |shot| {
                ralph_core::worker::cursor_tag_reply(shot, signal::is_terminated())
                    .map(|reply| (reply, shot.model.clone()))
            })
            .map_err(|e| e.message)
        }
        MemoryLaunch::OneShot(invocation) if command.harness == MemoryHarness::Fx => {
            run_fx_pass(command, invocation, batch, curator, |shot, failure| {
                ralph_core::chat_memory::fx_tag_reply(shot, failure, signal::is_terminated())
                    .map(|reply| {
                        (
                            reply,
                            shot.model.as_ref().map(|model| model.as_str().to_string()),
                        )
                    })
                    .map_err(|error| error.to_string())
            })
            .map_err(|e| e.message)
        }
        MemoryLaunch::OneShot(invocation) => {
            let (done, failure) =
                run_one_shot(command, invocation, batch, curator).map_err(|e| e.message)?;
            let run = memory_run(&done, failure);
            memory_tag_reply(&run, command.is_codex(), signal::is_terminated()).map(|reply| {
                (
                    reply,
                    done.stream_result
                        .metadata
                        .model
                        .map(ralph_core::stream::ModelName::into_string),
                )
            })
        }
        MemoryLaunch::Session(session) => {
            run_agy_pass(&command.prompt(batch), curator, session, |shot| {
                ralph_core::chat_memory::agy_tag_reply(
                    &shot.text,
                    &shot.tool_calls,
                    signal::is_terminated(),
                )
                .map(|reply| (reply, Some(shot.model.clone())))
            })
            .map_err(|e| e.message)
        }
    }
}

fn memory_tag_reply(
    run: &MemoryRun,
    codex: bool,
    terminated: bool,
) -> Result<ralph_core::chat_memory::CallReply, String> {
    let reply =
        ralph_core::chat_memory::tag_reply(run.failure, terminated, run.code, run.text.as_deref())?;
    if codex
        && reply.exited_ok
        && !serde_json::from_str::<serde_json::Value>(&reply.text)
            .is_ok_and(|value| value.is_array())
    {
        return Err("Codex returned invalid tag JSON".into());
    }
    Ok(reply)
}

pub(crate) struct Curator<'a> {
    pub kind: ralph_core::chat_memory::CallSite,
    pub store: &'a std::path::Path,
    pub run: Option<String>,
    pub timeout: u64,
}

struct CuratorRows {
    kind: ralph_core::chat_memory::CallSite,
    run: Option<String>,
    store: String,
    at: String,
    harness: MemoryHarness,
    model: Option<String>,
}

fn curator_rows(
    rows: &CuratorRows,
    done: &subprocess::StreamingSubprocessResult,
) -> Vec<ralph_core::chat_memory::LedgerRow> {
    if let Some(shot) = &done.stream_result.print {
        return cursor_curator_rows(rows, shot);
    }
    if let Some(shot) = &done.stream_result.fx {
        return fx_curator_rows(rows, shot);
    }
    let costs = &done.stream_result.costs;
    let mut metadata = done.stream_result.metadata.clone();
    let codex = rows.harness == MemoryHarness::Codex;
    let caps = if codex {
        if let Some(model) = rows
            .model
            .as_deref()
            .and_then(ralph_core::stream::ModelName::parse)
        {
            metadata.model.get_or_insert(model);
        }
        ralph_core::chat_backend::Caps {
            harness: "codex",
            cost: ralph_core::worker::Support::None,
            ..CLAUDE
        }
    } else {
        CLAUDE
    };
    ralph_core::chat_memory::usage_record(
        rows.kind.clone(),
        rows.at.clone(),
        costs,
        &metadata,
        &caps,
    )
    .map(|row| {
        if codex {
            row.with_per_thread_usage()
        } else {
            row
        }
    })
    .into_iter()
    .chain(ralph_core::chat_memory::subagent_records(
        &rows.at, costs, &metadata, &caps,
    ))
    .map(|row| {
        row.with_run(rows.run.clone())
            .with_store(Some(rows.store.clone()))
    })
    .collect()
}

pub(crate) fn run_curator(prompt: &str, curator: &Curator) -> Result<String, String> {
    let command = curator_command(curator)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| {
            format!(
                "nap.harness has no one-shot pass; use {}",
                MemoryHarness::NAMES
            )
        })?;
    run_curator_with_command(prompt, curator, &command).map_err(|e| e.message)
}

struct MemoryCommand {
    launch: MemoryLaunch,
    harness: MemoryHarness,
    model: Option<String>,
    fx_model: Option<ralph_core::chat_memory::FxModel>,
    instructions: Option<String>,
    _cursor_leftovers: Option<ralph_server::CursorPassLeftovers>,
    _workdir: Option<tempfile::TempDir>,
}

enum MemoryLaunch {
    OneShot(subprocess::Invocation),
    Session(AgySession),
}

struct AgySession {
    model: Option<String>,
    workdir: tempfile::TempDir,
}

impl MemoryCommand {
    fn is_codex(&self) -> bool {
        self.harness == MemoryHarness::Codex
    }

    fn stream(&self) -> Option<ralph_core::worker::OneShotStream> {
        use ralph_core::chat_memory::FxStream;
        use ralph_core::worker::{print_model, ExecStream, OneShotStream, PrintStream};
        match self.harness {
            MemoryHarness::Codex => Some(OneShotStream::Codex(Box::<ExecStream>::default())),
            MemoryHarness::Cursor => Some(OneShotStream::Cursor(PrintStream::new(print_model(
                self.model.as_deref(),
            )))),
            MemoryHarness::Fx => Some(OneShotStream::Fx(FxStream::new(self.fx_model.clone()))),
            MemoryHarness::Claude | MemoryHarness::Agy => None,
        }
    }

    fn prompt(&self, prompt: &str) -> String {
        match &self.instructions {
            Some(instructions) => format!("{instructions}\n\n{prompt}"),
            None => prompt.to_string(),
        }
    }
}

#[cfg(test)]
fn memory_command(
    harness: &str,
    model: &str,
    instructions: &str,
    claude: impl FnOnce() -> subprocess::Invocation,
) -> Result<MemoryCommand, Box<dyn std::error::Error>> {
    memory_command_with_fx(
        harness,
        model,
        instructions,
        &ralph_core::chat_memory::FxSelection::default(),
        claude,
    )
}

fn memory_command_with_fx(
    harness: &str,
    model: &str,
    instructions: &str,
    fx: &ralph_core::chat_memory::FxSelection,
    claude: impl FnOnce() -> subprocess::Invocation,
) -> Result<MemoryCommand, Box<dyn std::error::Error>> {
    let harness = MemoryHarness::parse(harness).ok_or_else(|| {
        format!(
            "unknown memory harness {harness:?}: use {}",
            MemoryHarness::NAMES
        )
    })?;
    let inlined = (harness.inlines_instructions() && !instructions.is_empty())
        .then(|| instructions.to_string());
    let model = ralph_core::chat_backend::harness_model(harness, model).map(str::to_string);
    let mut fx_model = None;
    let mut cursor_leftovers = None;
    let (launch, workdir) = match harness {
        MemoryHarness::Claude => (MemoryLaunch::OneShot(claude()), None),
        MemoryHarness::Codex => {
            let dir = tempfile::tempdir()?;
            let invocation = invoke::build_codex_memory_command(model.as_deref(), dir.path());
            (MemoryLaunch::OneShot(invocation), Some(dir))
        }
        MemoryHarness::Agy => {
            let session = AgySession {
                model: model.clone(),
                workdir: tempfile::tempdir()?,
            };
            (MemoryLaunch::Session(session), None)
        }
        MemoryHarness::Cursor => {
            let dir = tempfile::tempdir()?;
            cursor_leftovers = dirs::home_dir().and_then(|home| {
                ralph_server::CursorPassLeftovers::claim(&home, dir.path())
                    .inspect_err(|error| {
                        ralph_server::warn::warn(format!(
                            "Cannot clean up after this cursor pass: {error}"
                        ));
                    })
                    .ok()
            });
            let model = ralph_core::worker::print_model(model.as_deref());
            let invocation = subprocess::Invocation {
                program: ralph_core::worker::CURSOR_AGENT.command,
                args: ralph_core::worker::memory_print_args(dir.path(), model)
                    .into_iter()
                    .map(Into::into)
                    .collect(),
                env: Vec::new(),
                cwd: None,
            };
            (MemoryLaunch::OneShot(invocation), Some(dir))
        }
        MemoryHarness::Fx => {
            let dir = tempfile::tempdir()?;
            let resolved_model = fx.model.clone().or_else(|| {
                model
                    .as_deref()
                    .and_then(|raw| ralph_core::chat_memory::FxModel::parse(raw).ok())
            });
            let system = if instructions.is_empty() {
                ralph_core::chat_memory::FxSystem::Merge
            } else {
                ralph_core::chat_memory::FxSystem::Instructions(instructions)
            };
            let invocation = invoke::build_fx_memory_command(
                &ralph_core::chat_memory::FxAskOptions {
                    provider: fx.provider.as_ref(),
                    model: resolved_model.as_ref(),
                    effort: fx.effort.as_ref(),
                    system,
                },
                dir.path(),
            );
            fx_model = resolved_model;
            (MemoryLaunch::OneShot(invocation), Some(dir))
        }
    };
    Ok(MemoryCommand {
        launch,
        harness,
        model,
        fx_model,
        instructions: inlined,
        _cursor_leftovers: cursor_leftovers,
        _workdir: workdir,
    })
}

fn curator_command(curator: &Curator) -> Result<Option<MemoryCommand>, Box<dyn std::error::Error>> {
    let config_file = ralph_core::chat_thread::config_root(curator.store).join("config.toml");
    let config = ralph_server::config::AppConfig::load_layers(
        &ralph_server::config::config_path(),
        Some(&config_file),
    )?;
    let slot = ralph_core::chat_backend::memory_slot(config.nap_harness());
    if slot == ralph_core::chat_backend::MemorySlot::NoSlot {
        return Ok(None);
    }
    let home = dirs::home_dir();
    let nap = matches!(curator.kind, ralph_core::chat_memory::CallSite::Nap);
    let fx = config.fx_nap_selection()?;
    memory_command_with_fx(
        config.nap_harness(),
        &config.nap.model,
        &if nap {
            ralph_core::chat_memory::nap_system()
        } else {
            String::new()
        },
        &fx,
        || {
            if nap {
                invoke::build_nap_command(
                    &config.nap.model,
                    home.as_deref(),
                    config.claude.config_dir.as_deref(),
                )
            } else {
                invoke::build_memory_command(
                    &config.nap.model,
                    home.as_deref(),
                    config.claude.config_dir.as_deref(),
                )
            }
        },
    )
    .map(Some)
}

fn run_curator_with_command(
    prompt: &str,
    curator: &Curator,
    command: &MemoryCommand,
) -> Result<String, ralph_core::chat_memory::CuratorError> {
    let invocation = match &command.launch {
        MemoryLaunch::OneShot(invocation) if command.harness == MemoryHarness::Cursor => {
            return run_cursor_pass(
                command,
                invocation,
                prompt,
                curator,
                ralph_core::worker::cursor_nap_reply,
            );
        }
        MemoryLaunch::OneShot(invocation) if command.harness == MemoryHarness::Fx => {
            return run_fx_pass(command, invocation, prompt, curator, |shot, _| {
                ralph_core::chat_memory::fx_nap_reply(shot).map_err(|error| error.to_string())
            });
        }
        MemoryLaunch::OneShot(invocation) => invocation,
        MemoryLaunch::Session(session) => {
            return run_agy_pass(&command.prompt(prompt), curator, session, |shot| {
                ralph_core::chat_memory::agy_nap_reply(&shot.text, &shot.tool_calls)
                    .map_err(|error| error.to_string())
            });
        }
    };
    let (done, failure) = run_one_shot(command, invocation, prompt, curator)?;
    let run = memory_run(&done, failure);
    ralph_core::chat_memory::nap_summary(run.code, run.text.as_deref()).map_err(|message| {
        ralph_core::chat_memory::CuratorError {
            message,
            timed_out: false,
            exit: Some(run.code),
        }
    })
}

fn run_cursor_pass<T>(
    command: &MemoryCommand,
    invocation: &subprocess::Invocation,
    prompt: &str,
    curator: &Curator,
    reply: impl Fn(&ralph_core::worker::PrintShot) -> Result<T, String>,
) -> Result<T, ralph_core::chat_memory::CuratorError> {
    let failed = |message: String| ralph_core::chat_memory::CuratorError {
        message,
        timed_out: false,
        exit: None,
    };
    let (done, _) = run_one_shot(command, invocation, prompt, curator)?;
    let shot = done.stream_result.print.unwrap_or_default();
    reply(&shot).map_err(failed)
}

fn cursor_curator_rows(
    rows: &CuratorRows,
    shot: &ralph_core::worker::PrintShot,
) -> Vec<ralph_core::chat_memory::LedgerRow> {
    shot.usage
        .iter()
        .map(|usage| {
            ralph_core::worker::print_usage_record(rows.kind.clone(), rows.at.clone(), None, usage)
                .with_run(rows.run.clone())
                .with_store(Some(rows.store.clone()))
        })
        .collect()
}

fn run_fx_pass<T>(
    command: &MemoryCommand,
    invocation: &subprocess::Invocation,
    prompt: &str,
    curator: &Curator,
    reply: impl Fn(
        &ralph_core::chat_memory::FxShot,
        Option<ralph_core::retry::FailureKind>,
    ) -> Result<T, String>,
) -> Result<T, ralph_core::chat_memory::CuratorError> {
    let failed = |message: String| ralph_core::chat_memory::CuratorError {
        message,
        timed_out: false,
        exit: None,
    };
    let (done, failure) = run_one_shot(command, invocation, prompt, curator)?;
    let shot = done
        .stream_result
        .fx
        .unwrap_or_else(|| ralph_core::chat_memory::FxShot {
            outcome: ralph_core::chat_memory::FxOutcome::Failed(
                ralph_core::chat_memory::FxFailure::InvalidJson("fx produced no output".into()),
            ),
            usage: None,
            model: None,
        });
    reply(&shot, failure).map_err(failed)
}

fn fx_curator_rows(
    rows: &CuratorRows,
    shot: &ralph_core::chat_memory::FxShot,
) -> Vec<ralph_core::chat_memory::LedgerRow> {
    shot.usage
        .iter()
        .map(|usage| {
            ralph_core::chat_memory::fx_usage_record(rows.kind.clone(), rows.at.clone(), usage)
                .with_run(rows.run.clone())
                .with_store(Some(rows.store.clone()))
        })
        .collect()
}

fn agy_curator_rows(
    rows: &CuratorRows,
    model: &str,
    raw: &ralph_core::worker::AgyUsage,
) -> Result<Vec<ralph_core::chat_memory::LedgerRow>, &'static str> {
    let Some(usage) = ralph_core::worker::agy_turn_usage(raw)? else {
        return Ok(Vec::new());
    };
    let usage = ralph_core::worker::ModelUsage {
        model: model.to_string(),
        usage,
        long_prompt: false,
    };
    Ok(vec![ralph_core::chat_memory::worker_usage_record(
        rows.kind.clone(),
        rows.at.clone(),
        None,
        "agy",
        &usage,
    )
    .with_run(rows.run.clone())
    .with_store(Some(rows.store.clone()))])
}

fn curator_error(error: ralph_server::OneShotError) -> ralph_core::chat_memory::CuratorError {
    ralph_core::chat_memory::CuratorError {
        timed_out: matches!(error, ralph_server::OneShotError::TimedOut(_)),
        message: error.to_string(),
        exit: None,
    }
}

fn run_agy_pass<T>(
    prompt: &str,
    curator: &Curator,
    session: &AgySession,
    reply: impl Fn(&ralph_server::AcpOneShot) -> Result<T, String>,
) -> Result<T, ralph_core::chat_memory::CuratorError> {
    retry_agy_curator(
        || curator_row_context(curator, MemoryHarness::Agy, session.model.clone()),
        || {
            ralph_server::run_agy_one_shot(&ralph_server::OneShotRequest {
                cwd: session.workdir.path(),
                prompt,
                model: session.model.as_deref(),
                effort: None,
                timeout: std::time::Duration::from_secs(curator.timeout),
            })
        },
        reply,
        record_curator_rows,
        |delay| backoff::wait_unless(signal::is_terminated, delay),
    )
}

fn retry_agy_curator<T>(
    context: impl Fn() -> CuratorRows,
    mut shoot: impl FnMut() -> Result<ralph_server::AcpOneShot, ralph_server::OneShotError>,
    reply: impl Fn(&ralph_server::AcpOneShot) -> Result<T, String>,
    mut record: impl FnMut(Vec<ralph_core::chat_memory::LedgerRow>),
    wait: impl FnMut(std::time::Duration) -> bool,
) -> Result<T, ralph_core::chat_memory::CuratorError> {
    let mut attempt = || {
        let shot = shoot().map_err(curator_error)?;
        if let Some(raw) = &shot.usage {
            match agy_curator_rows(&context(), &shot.model, raw) {
                Ok(rows) => record(rows),
                Err(error) => {
                    ralph_server::warn::warn(format!("Failed to record chat usage: {error}"));
                }
            }
        }
        reply(&shot).map_err(|message| ralph_core::chat_memory::CuratorError {
            message,
            timed_out: false,
            exit: None,
        })
    };
    backoff::retry_on_outage(
        "chat memory curator",
        || match attempt() {
            Ok(value) => backoff::Attempt::Done(Ok(value)),
            Err(error) => {
                let failure = backoff::FailureText {
                    timed_out: false,
                    exit_code: 1,
                    text: error.message.clone(),
                };
                backoff::Attempt::Failed(Err(error), failure)
            }
        },
        wait,
    )
}

fn curator_row_context(
    curator: &Curator,
    harness: MemoryHarness,
    model: Option<String>,
) -> CuratorRows {
    CuratorRows {
        kind: curator.kind.clone(),
        run: curator.run.clone(),
        store: ralph_server::workers::usage_store(curator.store),
        at: chrono::Utc::now().to_rfc3339(),
        harness,
        model,
    }
}

fn record_curator_rows(rows: Vec<ralph_core::chat_memory::LedgerRow>) {
    warn_if_err(
        ralph_server::ledger::record_all(&ralph_server::chat::memory::usage_path(), rows),
        "Failed to record chat usage",
    );
}

fn retry_curator(
    context: impl Fn() -> CuratorRows,
    mut invoke: impl FnMut() -> backoff::SubprocessOutcome,
    mut record: impl FnMut(Vec<ralph_core::chat_memory::LedgerRow>),
    wait: impl FnMut(std::time::Duration) -> bool,
) -> backoff::SubprocessOutcome {
    backoff::retry_recording(
        "chat memory curator",
        || backoff::attempt_from(invoke()),
        |outcome| {
            if let Some(done) = subprocess::recorded(outcome) {
                record(curator_rows(&context(), done));
            }
        },
        wait,
    )
}

struct MemoryRun {
    code: i32,
    text: Option<String>,
    failure: Option<ralph_core::retry::FailureKind>,
}

fn memory_run(
    done: &subprocess::StreamingSubprocessResult,
    failure: Option<ralph_core::retry::FailureKind>,
) -> MemoryRun {
    MemoryRun {
        code: done.exit_code,
        text: stream_processor::extract_response_text(&done.stream_result.output_blocks),
        failure,
    }
}

type OneShotRun = (
    subprocess::StreamingSubprocessResult,
    Option<ralph_core::retry::FailureKind>,
);

fn run_one_shot(
    command: &MemoryCommand,
    invocation: &subprocess::Invocation,
    prompt: &str,
    curator: &Curator,
) -> Result<OneShotRun, ralph_core::chat_memory::CuratorError> {
    let theme_config = highlight::ThemeConfig::from_config_and_env().without_emphasis();
    let stdin = invoke::prompt_stdin(&command.prompt(prompt));
    let outcome = retry_curator(
        || curator_row_context(curator, command.harness, command.model.clone()),
        || {
            turn_sink::TerminalSink::plain(&theme_config)
                .map_err(|error| subprocess::SubprocessError::Theme(error.to_string()))
                .and_then(|sink| {
                    subprocess::invoke_subprocess_silent(
                        &subprocess::SpinnerSubprocessConfig {
                            command: invocation.clone(),
                            timeout_secs: Some(curator.timeout),
                            verbose_tools: stream_processor::VerboseToolsConfig::new(),
                            show_tools: std::io::stdout().is_terminal(),
                            terminated: signal::is_terminated,
                            sink: std::sync::Arc::new(sink),
                            gate: None,
                            interrupt: None,
                            stdin: Some(stdin.clone()),
                        },
                        command.stream(),
                    )
                })
        },
        record_curator_rows,
        |delay| backoff::wait_unless(signal::is_terminated, delay),
    );
    let failure = backoff::final_tag_failure_kind(&outcome);
    let result = outcome.map_err(|e| ralph_core::chat_memory::CuratorError {
        timed_out: matches!(e, subprocess::SubprocessError::Timeout { .. }),
        exit: e.partial_result().map(|partial| partial.exit_code),
        message: e.to_string(),
    })?;
    if command.harness != MemoryHarness::Claude && result.exit_code != 0 {
        return Err(ralph_core::chat_memory::CuratorError {
            message: if result.stderr.is_empty() {
                format!(
                    "{} exited with status {}",
                    command.harness.caps().harness,
                    result.exit_code
                )
            } else {
                result.stderr.clone()
            },
            timed_out: false,
            exit: Some(result.exit_code),
        });
    }
    Ok((result, failure))
}

#[cfg(test)]
#[path = "memory_pass_tests.rs"]
mod tests;
