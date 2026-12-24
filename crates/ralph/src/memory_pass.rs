use crate::cli::{ChatNapArgs, ChatTagArgs};
#[cfg(test)]
use crate::stream_processor;
use crate::{chat, signal};
use ralph_core::chat_backend::MemoryHarness;
use ralph_server::backoff;
use ralph_server::invoke;
use ralph_server::subprocess;
use ralph_server::warn::warn_if_err;
pub(crate) mod text;

#[cfg(test)]
use text::{
    agy_curator_rows, curator_rows, cursor_curator_rows, fx_curator_rows, run_text_once_with,
};
use text::{
    prepare_text_pass, run_text_once, AgySession, CuratorRows, TextCommand, TextLaunch, TextReply,
};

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
    let loaded = ralph_server::config::AppConfig::load();
    match ralph_core::chat_memory::tag_plan(
        loaded.as_ref().map(|c| c.chat.tag_entries),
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
    let command = prepare_text_pass(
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
    command: &TextCommand,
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

fn tag_call(command: &TextCommand, batch: &str, curator: &Curator) -> Result<ModelReply, String> {
    match &command.launch {
        TextLaunch::OneShot(invocation) if command.harness == MemoryHarness::Cursor => {
            run_cursor_pass(command, invocation, batch, curator, |shot| {
                ralph_core::worker::cursor_tag_reply(shot, signal::is_terminated())
                    .map(|reply| (reply, shot.model.clone()))
            })
            .map_err(|e| e.message)
        }
        TextLaunch::OneShot(invocation) if command.harness == MemoryHarness::Fx => {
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
        TextLaunch::OneShot(invocation) => {
            let pass = run_one_shot(command, invocation, batch, curator).map_err(|e| e.message)?;
            memory_tag_reply(&pass.run, command.is_codex(), signal::is_terminated())
                .map(|reply| (reply, Some(pass.model)))
        }
        TextLaunch::Session(session) => {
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

fn curator_command(curator: &Curator) -> Result<Option<TextCommand>, Box<dyn std::error::Error>> {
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
    prepare_text_pass(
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
    command: &TextCommand,
) -> Result<String, ralph_core::chat_memory::CuratorError> {
    let invocation = match &command.launch {
        TextLaunch::OneShot(invocation) if command.harness == MemoryHarness::Cursor => {
            return run_cursor_pass(
                command,
                invocation,
                prompt,
                curator,
                ralph_core::worker::cursor_nap_reply,
            );
        }
        TextLaunch::OneShot(invocation) if command.harness == MemoryHarness::Fx => {
            return run_fx_pass(command, invocation, prompt, curator, |shot, _| {
                ralph_core::chat_memory::fx_nap_reply(shot).map_err(|error| error.to_string())
            });
        }
        TextLaunch::OneShot(invocation) => invocation,
        TextLaunch::Session(session) => {
            return run_agy_pass(&command.prompt(prompt), curator, session, |shot| {
                ralph_core::chat_memory::agy_nap_reply(&shot.text, &shot.tool_calls)
                    .map_err(|error| error.to_string())
            });
        }
    };
    let run = run_one_shot(command, invocation, prompt, curator)?.run;
    ralph_core::chat_memory::nap_summary(run.code, run.text.as_deref()).map_err(|message| {
        ralph_core::chat_memory::CuratorError {
            message,
            timed_out: false,
            exit: Some(run.code),
        }
    })
}

fn run_cursor_pass<T>(
    command: &TextCommand,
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
    let pass = run_one_shot(command, invocation, prompt, curator)?;
    let shot = pass.done.stream_result.print.unwrap_or_default();
    reply(&shot).map_err(failed)
}

fn run_fx_pass<T>(
    command: &TextCommand,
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
    let pass = run_one_shot(command, invocation, prompt, curator)?;
    let shot = pass
        .done
        .stream_result
        .fx
        .unwrap_or_else(|| ralph_core::chat_memory::FxShot {
            outcome: ralph_core::chat_memory::FxOutcome::Failed(
                ralph_core::chat_memory::FxFailure::InvalidJson("fx produced no output".into()),
            ),
            usage: None,
            model: None,
        });
    reply(&shot, pass.run.failure).map_err(failed)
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
        || text::run_session_once(session, prompt, curator.timeout),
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
            record(text::agy_curator_rows(&context(), &shot.model, raw));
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

fn retry_text_curator(
    mut invoke: impl FnMut() -> Result<TextReply, Box<text::PassFailure>>,
    mut record: impl FnMut(Vec<ralph_core::chat_memory::LedgerRow>),
    wait: impl FnMut(std::time::Duration) -> bool,
) -> TextReply {
    backoff::retry_on_outage(
        "chat memory curator",
        || {
            let mut reply = invoke().unwrap_or_else(|failure| failure.partial);
            if subprocess::recorded(&reply.outcome).is_some() {
                record(std::mem::take(&mut reply.rows));
            }
            backoff::attempt_from(reply.outcome).map(|outcome| TextReply { outcome, ..reply })
        },
        wait,
    )
}

struct MemoryRun {
    code: i32,
    text: Option<String>,
    failure: Option<ralph_core::retry::FailureKind>,
}

struct OneShotRun {
    done: subprocess::StreamingSubprocessResult,
    run: MemoryRun,
    model: String,
}

fn run_one_shot(
    command: &TextCommand,
    invocation: &subprocess::Invocation,
    prompt: &str,
    curator: &Curator,
) -> Result<OneShotRun, ralph_core::chat_memory::CuratorError> {
    let reply = retry_text_curator(
        || {
            run_text_once(command, invocation, prompt, curator.timeout, || {
                curator_row_context(curator, command.harness, command.model.clone())
            })
        },
        record_curator_rows,
        |delay| backoff::wait_unless(signal::is_terminated, delay),
    );
    let failure = backoff::final_tag_failure_kind(&reply.outcome);
    let result = reply
        .outcome
        .map_err(|e| ralph_core::chat_memory::CuratorError {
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
    Ok(OneShotRun {
        run: MemoryRun {
            code: result.exit_code,
            text: reply.text,
            failure,
        },
        model: reply.model,
        done: result,
    })
}

#[cfg(test)]
#[path = "memory_pass_tests.rs"]
mod tests;
