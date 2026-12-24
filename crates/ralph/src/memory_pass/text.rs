use crate::{highlight, signal, stream_processor, turn_sink};
use ralph_core::chat_backend::{MemoryHarness, CLAUDE};
use ralph_server::{backoff, invoke, subprocess};
use std::io::IsTerminal;

pub(crate) struct CuratorRows {
    pub(crate) kind: ralph_core::chat_memory::CallSite,
    pub(crate) run: Option<String>,
    pub(crate) store: String,
    pub(crate) at: String,
    pub(crate) harness: MemoryHarness,
    pub(crate) model: Option<String>,
}

pub(crate) fn curator_rows(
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

pub(crate) struct TextCommand {
    pub(crate) launch: TextLaunch,
    pub(crate) harness: MemoryHarness,
    pub(crate) model: Option<String>,
    fx_model: Option<ralph_core::chat_memory::FxModel>,
    instructions: Option<String>,
    _cursor_leftovers: Option<ralph_server::CursorPassLeftovers>,
    _workdir: Option<tempfile::TempDir>,
}

pub(crate) enum TextLaunch {
    OneShot(subprocess::Invocation),
    Session(AgySession),
}

pub(crate) struct AgySession {
    pub(crate) model: Option<String>,
    pub(crate) workdir: tempfile::TempDir,
}

impl TextCommand {
    pub(crate) fn is_codex(&self) -> bool {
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

    pub(crate) fn prompt(&self, prompt: &str) -> String {
        match &self.instructions {
            Some(instructions) => format!("{instructions}\n\n{prompt}"),
            None => prompt.to_string(),
        }
    }
}

pub(crate) fn prepare_text_pass(
    harness: &str,
    model: &str,
    instructions: &str,
    fx: &ralph_core::chat_memory::FxSelection,
    claude: impl FnOnce() -> subprocess::Invocation,
) -> Result<TextCommand, Box<dyn std::error::Error>> {
    let harness = MemoryHarness::parse(harness).ok_or_else(|| {
        format!(
            "unknown memory harness {harness:?}: use {}",
            MemoryHarness::NAMES
        )
    })?;
    let inlined = (harness.text_policy().inlines_instructions && !instructions.is_empty())
        .then(|| instructions.to_string());
    let model = ralph_core::chat_backend::harness_model(harness, model).map(str::to_string);
    let mut fx_model = None;
    let mut cursor_leftovers = None;
    let (launch, workdir) = match harness {
        MemoryHarness::Claude => (TextLaunch::OneShot(claude()), None),
        MemoryHarness::Codex => {
            let dir = tempfile::tempdir()?;
            let invocation = invoke::build_codex_memory_command(model.as_deref(), dir.path());
            (TextLaunch::OneShot(invocation), Some(dir))
        }
        MemoryHarness::Agy => {
            let session = AgySession {
                model: model.clone(),
                workdir: tempfile::tempdir()?,
            };
            (TextLaunch::Session(session), None)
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
            (TextLaunch::OneShot(invocation), Some(dir))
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
            (TextLaunch::OneShot(invocation), Some(dir))
        }
    };
    Ok(TextCommand {
        launch,
        harness,
        model,
        fx_model,
        instructions: inlined,
        _cursor_leftovers: cursor_leftovers,
        _workdir: workdir,
    })
}

pub(crate) fn cursor_curator_rows(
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

pub(crate) fn fx_curator_rows(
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

pub(crate) fn agy_curator_rows(
    rows: &CuratorRows,
    model: &str,
    raw: &ralph_core::worker::AgyUsage,
) -> Vec<ralph_core::chat_memory::LedgerRow> {
    let Some(reconciled) = ralph_core::worker::agy_turn_usage(raw) else {
        return Vec::new();
    };
    if reconciled.inconsistent {
        ralph_server::warn::warn(format!(
            "agy reported inconsistent token usage for memory pass (totalTokens={}); recording raw counters",
            raw.total
        ));
    }
    let usage = ralph_core::worker::ModelUsage {
        model: model.to_string(),
        usage: reconciled.usage,
        long_prompt: false,
    };
    vec![ralph_core::chat_memory::worker_usage_record(
        rows.kind.clone(),
        rows.at.clone(),
        None,
        "agy",
        &usage,
    )
    .with_run(rows.run.clone())
    .with_store(Some(rows.store.clone()))]
}

#[derive(Debug)]
pub(crate) struct TextReply {
    pub(crate) text: Option<String>,
    pub(crate) model: String,
    pub(crate) rows: Vec<ralph_core::chat_memory::LedgerRow>,
    pub(crate) outcome: backoff::SubprocessOutcome,
}

#[derive(Debug)]
pub(crate) struct PassFailure {
    pub(crate) partial: TextReply,
}

pub(crate) fn run_text_once_with(
    command: &TextCommand,
    context: impl FnOnce() -> CuratorRows,
    invoke: impl FnOnce() -> backoff::SubprocessOutcome,
) -> Result<TextReply, Box<PassFailure>> {
    let outcome = invoke();
    let done = subprocess::recorded(&outcome);
    let text = done.and_then(|done| {
        let stream = &done.stream_result;
        if let Some(shot) = &stream.print {
            return shot.text.clone();
        }
        if let Some(shot) = &stream.fx {
            return match &shot.outcome {
                ralph_core::chat_memory::FxOutcome::Reply(text) => Some(text.clone()),
                _ => None,
            };
        }
        stream_processor::extract_response_text(&stream.output_blocks)
    });
    let reported = done.and_then(|done| {
        let stream = &done.stream_result;
        stream
            .print
            .as_ref()
            .and_then(|shot| shot.model.as_deref())
            .or_else(|| {
                stream
                    .fx
                    .as_ref()
                    .and_then(|shot| shot.model.as_ref().map(|model| model.as_str()))
            })
            .or_else(|| stream.metadata.model.as_ref().map(|model| model.as_str()))
    });
    let model = command
        .harness
        .ran_model(reported, command.model.as_deref());
    let rows = done
        .map(|done| curator_rows(&context(), done))
        .unwrap_or_default();
    let failed = outcome.is_err();
    let reply = TextReply {
        text,
        model,
        rows,
        outcome,
    };
    if failed {
        return Err(Box::new(PassFailure { partial: reply }));
    }
    Ok(reply)
}

pub(crate) fn run_text_once(
    command: &TextCommand,
    invocation: &subprocess::Invocation,
    input: &str,
    timeout: u64,
    context: impl FnOnce() -> CuratorRows,
) -> Result<TextReply, Box<PassFailure>> {
    let theme = highlight::ThemeConfig::from_config_and_env().without_emphasis();
    let stdin = invoke::prompt_stdin(&command.prompt(input));
    run_text_once_with(command, context, || {
        let sink = turn_sink::TerminalSink::plain(&theme)
            .map_err(|error| subprocess::SubprocessError::Theme(error.to_string()))?;
        subprocess::invoke_subprocess_silent(
            &subprocess::SpinnerSubprocessConfig {
                command: invocation.clone(),
                timeout_secs: Some(timeout),
                verbose_tools: stream_processor::VerboseToolsConfig::new(),
                show_tools: std::io::stdout().is_terminal(),
                terminated: signal::is_terminated,
                sink: std::sync::Arc::new(sink),
                gate: None,
                interrupt: None,
                stdin: Some(stdin),
            },
            command.stream(),
        )
    })
}

pub(crate) fn run_session_once(
    session: &AgySession,
    prompt: &str,
    timeout: u64,
) -> Result<ralph_server::AcpOneShot, ralph_server::OneShotError> {
    ralph_server::run_agy_one_shot(&ralph_server::OneShotRequest {
        cwd: session.workdir.path(),
        prompt,
        model: session.model.as_deref(),
        effort: None,
        timeout: std::time::Duration::from_secs(timeout),
    })
}
