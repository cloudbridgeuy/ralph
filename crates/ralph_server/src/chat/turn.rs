use crate::backoff::{attempt_from, retry_recording, wait_unless, Attempt};
use crate::chat::backend::{ChatBackend, ChatLaunch, ChatSession, TurnIo};
use crate::chat::cut_off;
use crate::chat::fork::{fork_view, Fork};
use crate::chat::memory::{usage_path, NapWait, Store, NAP_WAIT_LIMIT};
use crate::chat::skills::{ensure_runtime_files, RuntimeFiles};
use crate::chat::socket::serve::SocketHandle;
use crate::chat::stage;
use crate::chat::suggestion::SuggestionCell;
use crate::history_log;
use crate::ledger;
use crate::subprocess::spawn_detached;
use crate::subprocess::{recorded, OutputGate, StreamingSubprocessResult, SubprocessError};
use crate::timing;
use crate::watches::locked;
use crate::workers::usage_store;
use chrono::{DateTime, Utc};
use ralph_core::cancel::CancelToken;
use ralph_core::chat::{
    build_nap_args, build_tag_args, hit_blocking_limit, reset_reason, turn_prompt, ChatSystem,
    CustomPrompt, ReplyDisplay, ResetLimits, VIEW_LINES,
};
use ralph_core::chat_capabilities::ChatCapabilities;
use ralph_core::chat_cut_off::{CutTurn, Leftover};
use ralph_core::chat_denied::{Denials, Denied};
use ralph_core::chat_input::{turn_end, TurnEnd, TurnSignals};
use ralph_core::chat_local::{notice_record, turn_texts, unseen_lines};
use ralph_core::chat_memory::{
    carry_metadata, reply_entries, resolve_scope, scope_label, split_view, subagent_records,
    trigger_entries, turn_row, usage_record, view_line_ids, view_stats, CallSite, Role, Trigger,
    TurnTiming, ViewSplit,
};
use ralph_core::chat_process::ResetReason;
use ralph_core::chat_send_it::SendItRunId;
use ralph_core::chat_skills::{expand_slash_command, ChatSkill};
use ralph_core::chat_stage::{next_mark, stage_due, stage_text, StageMark};
use ralph_core::chat_status::Status;
use ralph_core::chat_suggestion::{from_reply, Suggestion};
use ralph_core::chat_thread::Scope;
use ralph_core::stream::blocks::{extract_response_text, OutputBlock};
use ralph_core::stream::IterationMetadata;
use ralph_core::turn_event::{TurnEvent, TurnSink, Wait};
use ralph_core::wire::price::PriceOverride;
use ralph_core::wire::provider::{provider, ProviderId};
use ralph_core::wire::view::Pricing;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self};
use std::num::NonZeroI32;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::Instant;

fn shown_output(blocks: &[OutputBlock]) -> bool {
    blocks
        .iter()
        .any(|block| !matches!(block, OutputBlock::Separator))
}

fn background_command(
    exe: Option<&Path>,
    args: Vec<OsString>,
    store: &Path,
) -> io::Result<Command> {
    let exe =
        exe.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "ralph executable not found"))?;
    let mut command = Command::new(exe);
    command
        .args(args)
        .envs([ralph_core::worker::inbox_env(&std::fs::canonicalize(
            store,
        )?)]);
    Ok(command)
}

fn spawn_nap(exe: Option<&Path>, store: &Path, run: &str) -> io::Result<()> {
    spawn_detached(&mut background_command(
        exe,
        build_nap_args(store, run),
        store,
    )?)
}

fn spawn_tag(exe: Option<&Path>, store: &Path, run: &str) -> io::Result<()> {
    spawn_detached(&mut background_command(
        exe,
        build_tag_args(store, run),
        store,
    )?)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnOutcome {
    Replied,
    Denied,
    Unanswered,
    Exit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnCompletion {
    Replied,
    Denied,
    NoReply,
    Cancelled,
    Failed,
    Exit,
}

impl From<TurnCompletion> for TurnOutcome {
    fn from(completion: TurnCompletion) -> Self {
        match completion {
            TurnCompletion::Replied => TurnOutcome::Replied,
            TurnCompletion::Denied => TurnOutcome::Denied,
            TurnCompletion::NoReply | TurnCompletion::Cancelled | TurnCompletion::Failed => {
                TurnOutcome::Unanswered
            }
            TurnCompletion::Exit => TurnOutcome::Exit,
        }
    }
}

fn logged_before_reply(trigger: Trigger) -> bool {
    trigger == Trigger::Worker
}

fn turn_ok<T: Copy + Into<TurnOutcome>>(outcome: &Result<T, Box<dyn std::error::Error>>) -> bool {
    matches!(
        outcome.as_ref().ok().copied().map(Into::into),
        Some(TurnOutcome::Replied | TurnOutcome::Denied)
    )
}

fn left_behind<T: Copy + Into<TurnOutcome>>(
    outcome: &Result<T, Box<dyn std::error::Error>>,
    cut: CutTurn,
) -> Leftover {
    match outcome.as_ref().ok().copied().map(Into::into) {
        Some(TurnOutcome::Exit) => Leftover::Known(cut),
        _ => Leftover::None,
    }
}

pub fn draft_after(outcome: TurnOutcome, message: String) -> Option<String> {
    (outcome == TurnOutcome::Unanswered).then_some(message)
}

#[derive(Debug, PartialEq, Eq)]
enum NoReply {
    ContextFull,
    ErrorExit { exit_code: NonZeroI32 },
    NoText { unreadable_lines: usize },
}

impl NoReply {
    fn message(&self) -> String {
        match self {
            Self::ContextFull => "chat context is full (blocking_limit); restarting claude from the memory store on the next turn".to_string(),
            Self::ErrorExit { exit_code } => format!("chat turn failed (exit {exit_code})"),
            Self::NoText {
                unreadable_lines: 0,
            } => "chat turn failed: no reply text".to_string(),
            Self::NoText { unreadable_lines } => {
                let noun = if *unreadable_lines == 1 {
                    "line"
                } else {
                    "lines"
                };
                format!("chat turn failed: no reply text ({unreadable_lines} unreadable output {noun})")
            }
        }
    }

    fn reset_reason(&self) -> ResetReason {
        match self {
            Self::ContextFull => ResetReason::Tokens,
            Self::ErrorExit { .. } | Self::NoText { .. } => ResetReason::Restart,
        }
    }
}

fn turn_reply(result: &StreamingSubprocessResult) -> Result<String, NoReply> {
    if hit_blocking_limit(&result.stream_result.costs) {
        return Err(NoReply::ContextFull);
    }
    if let Some(exit_code) = NonZeroI32::new(result.exit_code) {
        return Err(NoReply::ErrorExit { exit_code });
    }
    extract_response_text(&result.stream_result.output_blocks).ok_or(NoReply::NoText {
        unreadable_lines: result.stream_result.unreadable_lines,
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Reply {
    Text(String),
    Denied(Denials),
}

impl Reply {
    fn rows(&self) -> Vec<(Role, String)> {
        match self {
            Self::Text(text) => reply_entries(text),
            Self::Denied(denials) => vec![(Role::User, notice_record(&denials.note()))],
        }
    }
}

fn settled_reply(reply: Result<String, NoReply>, denied: Vec<Denied>) -> Result<Reply, NoReply> {
    match reply {
        Ok(text) => Ok(Reply::Text(text)),
        Err(NoReply::NoText {
            unreadable_lines: 0,
        }) => Denials::new(denied)
            .map(Reply::Denied)
            .ok_or(NoReply::NoText {
                unreadable_lines: 0,
            }),
        Err(none) => Err(none),
    }
}

/// Clears the in-flight turn marker on every exit path (reply, cancel, error).
struct PendingTurn<'a>(&'a Store);

impl Drop for PendingTurn<'_> {
    fn drop(&mut self) {
        self.0.clear_pending_turn();
    }
}

struct TurnInput<'a> {
    sent: &'a str,
    live: &'a str,
    stage: &'a str,
    cancel: &'a CancelToken,
}

#[derive(Debug, Clone, Copy)]
pub struct TurnOrigin<'a> {
    pub trigger: Trigger,
    pub send_it_run: Option<&'a SendItRunId>,
}

impl From<Trigger> for TurnOrigin<'_> {
    fn from(trigger: Trigger) -> Self {
        TurnOrigin {
            trigger,
            send_it_run: None,
        }
    }
}

struct TurnRequest<'a> {
    trigger: Trigger,
    send_it_run: Option<&'a SendItRunId>,
    logged: &'a [String],
    message: &'a str,
    cancel: &'a CancelToken,
}

struct Launch {
    system: ChatSystem,
    split: ViewSplit,
    first_prompt: String,
    reset: Option<ResetReason>,
}

struct Tried {
    result: Result<StreamingSubprocessResult, SubprocessError>,
    launch: Option<Launch>,
    ran: bool,
}

pub type Stamp = Arc<Mutex<Option<DateTime<Utc>>>>;

pub struct Turn {
    pub store: Store,
    pub store_dir: PathBuf,
    pub fork: Option<Fork>,
    pub runtime_files: RuntimeFiles,
    pub socket: SocketHandle,
    pub skills: Vec<ChatSkill>,
    pub custom_prompt: CustomPrompt,
    pub reply_display: ReplyDisplay,
    pub capabilities: ChatCapabilities,
    pub backend: Arc<dyn ChatBackend>,
    pub session: Arc<Mutex<Option<Box<dyn ChatSession>>>>,
    pub process_turns: AtomicU64,
    pub reset: Mutex<Option<ResetReason>>,
    pub live: Arc<AtomicBool>,
    pub reset_limits: ResetLimits,
    pub recent_history_tokens: usize,
    pub gate: Arc<OutputGate>,
    pub run: String,
    pub suggestions: SuggestionCell<Suggestion>,
    pub last_turn_end: Stamp,
    pub identity: Arc<Mutex<IterationMetadata>>,
    pub last_cost_usd: Mutex<Option<f64>>,
    pub prices: BTreeMap<String, PriceOverride>,
    pub timing: Mutex<TurnTiming>,
    pub seen_len: Mutex<Option<usize>>,
    pub status: Box<dyn Fn() -> Status + Send + Sync>,
    pub stage_mark: Mutex<Option<StageMark>>,
    pub sink: Arc<dyn TurnSink>,
    pub show_tools: bool,
    pub terminated: fn() -> bool,
    pub exe: Option<PathBuf>,
}

impl Turn {
    fn print_rule(&self) {
        self.sink.emit(TurnEvent::Rule);
    }

    fn print_rule_after(&self, blocks: &[OutputBlock]) {
        if shown_output(blocks) {
            self.print_rule();
        }
    }

    fn warn(&self, message: impl std::fmt::Display) {
        self.sink.emit(TurnEvent::Warning(message.to_string()));
    }

    fn warn_if_err<T, E: std::fmt::Display>(&self, result: Result<T, E>, context: &str) {
        if let Err(e) = result {
            self.warn(format!("{context}: {e}"));
        }
    }

    fn note_timing(&self, update: impl FnOnce(TurnTiming) -> TurnTiming) {
        let mut held = locked(&self.timing);
        *held = update(*held);
    }

    fn note_reset(&self, reason: ResetReason) {
        locked(&self.reset).get_or_insert(reason);
    }

    fn live_or_note(&self, held: Option<Box<dyn ChatSession>>) -> Option<Box<dyn ChatSession>> {
        let mut held = held?;
        if held.is_alive() {
            return Some(held);
        }
        self.note_reset(ResetReason::Restart);
        None
    }

    fn unseen(&self) -> io::Result<Vec<String>> {
        let seen = *locked(&self.seen_len);
        match seen {
            Some(seen) if seen < self.store.log_len()? => {
                Ok(unseen_lines(&self.store.load_log_quiet()?.0, Some(seen)))
            }
            _ => Ok(Vec::new()),
        }
    }

    pub fn take_cost(&self) -> Option<f64> {
        locked(&self.last_cost_usd).take()
    }

    fn take_session(&self) -> Option<Box<dyn ChatSession>> {
        let held = match self.session.try_lock() {
            Ok(mut slot) => slot.take(),
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner().take(),
            Err(TryLockError::WouldBlock) => {
                self.sink.emit(TurnEvent::Busy(Wait::Response));
                let taken = locked(&self.session).take();
                self.sink.emit(TurnEvent::Idle);
                taken
            }
        };
        self.live_or_note(held)
    }

    fn drop_session(&self, reason: ResetReason) {
        if locked(&self.session).take().is_some() {
            self.note_reset(reason);
        }
    }

    pub fn run(
        &self,
        origin: TurnOrigin,
        logged: &[String],
        message: &str,
        cancel: &CancelToken,
    ) -> Result<TurnOutcome, Box<dyn std::error::Error>> {
        self.completion(origin, logged, message, cancel)
            .map(TurnOutcome::from)
    }

    pub fn completion(
        &self,
        origin: TurnOrigin,
        logged: &[String],
        message: &str,
        cancel: &CancelToken,
    ) -> Result<TurnCompletion, Box<dyn std::error::Error>> {
        let started = Instant::now();
        let mark = history_log::begin_turn(&self.store_dir, &self.run);
        *locked(&self.timing) = TurnTiming::default();
        locked(&self.last_cost_usd).take();
        let mut view = Vec::new();
        let request = TurnRequest {
            trigger: origin.trigger,
            send_it_run: origin.send_it_run,
            logged,
            message,
            cancel,
        };
        let outcome = self.run_turn(&request, &mut view);
        let elapsed = started.elapsed();
        let turn_timing = *locked(&self.timing);
        timing::record(&self.store_dir, Some(&self.run), |key| {
            turn_row(key, elapsed, &turn_timing, turn_ok(&outcome))
        });
        let fork = self.fork.as_ref().map(|fork| &fork.name);
        history_log::end_turn(
            &self.store_dir,
            &self.run,
            &mark,
            &scope_label(&resolve_scope(&Scope::Own, fork)),
            view,
        );
        *locked(&self.last_turn_end) = Some(chrono::Utc::now());
        self.live
            .store(locked(&self.session).is_some(), Ordering::SeqCst);
        outcome
    }

    fn run_turn(
        &self,
        request: &TurnRequest,
        view: &mut Vec<String>,
    ) -> Result<TurnCompletion, Box<dyn std::error::Error>> {
        let cut = CutTurn {
            trigger: request.trigger,
            lines: request.logged.to_vec(),
            log_len: self.store.log_len()?,
        };
        cut_off::begin(&self.store, &cut)?;
        let _pending = PendingTurn(&self.store);
        let outcome = self.take_turn(request, view);
        self.warn_if_err(
            cut_off::record(&self.store, &left_behind(&outcome, cut)),
            "Failed to record the cut-off turn",
        );
        outcome
    }

    fn take_turn(
        &self,
        request: &TurnRequest,
        view: &mut Vec<String>,
    ) -> Result<TurnCompletion, Box<dyn std::error::Error>> {
        let TurnRequest {
            trigger,
            send_it_run,
            logged,
            message,
            cancel,
        } = *request;
        self.warn_if_err(
            stage::expire_due(&self.store, &self.store_dir),
            "Failed to expire stage items",
        );
        let unseen = self.unseen().unwrap_or_else(|e| {
            self.warn(format!("Failed to read the chat log for the catch-up: {e}"));
            Vec::new()
        });
        let sent = match trigger {
            Trigger::User | Trigger::SendIt => expand_slash_command(message, &self.skills),
            Trigger::Worker => Cow::Borrowed(message),
        };
        let thread = self.fork.as_ref().map(|fork| &fork.name);
        let thread_label = self.fork.as_ref().map(|fork| fork.meta.label(&fork.name));
        let rendered = if self.capabilities.stage {
            stage::rendered(&self.store_dir, &(self.status)(), thread_label.as_ref())
                .unwrap_or_else(|e| {
                    self.warn(format!("Failed to read the stage: {e}"));
                    String::new()
                })
        } else {
            String::new()
        };
        let due = stage_due(locked(&self.stage_mark).as_ref(), &rendered, thread);
        let live_stage = if due { stage_text(&rendered) } else { "" };
        let texts = turn_texts(&unseen, live_stage, &sent, logged);
        let pre_log_len = logged_before_reply(trigger)
            .then(|| self.store.log_len())
            .transpose()?;
        if logged_before_reply(trigger) {
            self.append_logged(trigger, &texts.logged)?;
        }
        let input = TurnInput {
            sent: &sent,
            live: &texts.live,
            stage: &rendered,
            cancel,
        };
        self.print_rule();
        let mut session = self.take_session();
        let early = turn_end(&TurnSignals {
            cancelled: cancel.is_cancelled(),
            terminated: false,
        });
        if early == TurnEnd::Cancelled {
            *locked(&self.session) = session;
            self.warn("Turn cancelled.");
            return Ok(TurnCompletion::Cancelled);
        }
        let tried = retry_recording(
            "chat turn",
            || {
                let mut launch = None;
                self.suggestions.clear();
                self.gate.take_denied();
                let (live, result, ran) =
                    self.attempt(session.take(), pre_log_len, &input, &mut launch);
                session = live;
                let attempt = if stopped(cancel, self.terminated) {
                    Attempt::Done(result)
                } else {
                    let attempt = attempt_from(result);
                    if matches!(attempt, Attempt::Failed(..)) && session.take().is_some() {
                        self.note_reset(ResetReason::Restart);
                    }
                    attempt
                };
                attempt.map(|result| Tried {
                    result,
                    launch,
                    ran,
                })
            },
            |tried| self.record_try(trigger, send_it_run, tried),
            |delay| {
                let waited_from = Instant::now();
                let keep_waiting = wait_unless(|| stopped(cancel, self.terminated), delay);
                self.note_timing(|held| held.with_outage_wait(waited_from.elapsed()));
                keep_waiting
            },
        );
        *locked(&self.session) = self.live_or_note(session);
        let Tried {
            result,
            launch,
            ran,
        } = tried;
        let process_turns = self.process_turns.load(Ordering::SeqCst);
        if ran {
            let mut mark = locked(&self.stage_mark);
            *mark = Some(next_mark(mark.as_ref(), launch.is_some(), due, &rendered));
        }
        let end = turn_end(&TurnSignals {
            cancelled: cancel.is_cancelled(),
            terminated: (self.terminated)(),
        });
        if !keeps_session(&end) {
            self.drop_session(ResetReason::Restart);
        }
        if let Some(spawned) = &launch {
            *view = view_line_ids(
                &[
                    spawned.split.older.as_slice(),
                    spawned.split.middle.as_slice(),
                    spawned.split.tail.as_slice(),
                ]
                .concat(),
            );
        }
        match end {
            TurnEnd::Exit => return Ok(TurnCompletion::Exit),
            TurnEnd::Cancelled => {
                if let Ok(partial) = &result {
                    self.print_rule_after(&partial.stream_result.output_blocks);
                }
                self.warn("Turn cancelled.");
                return Ok(TurnCompletion::Cancelled);
            }
            TurnEnd::Completed => {}
        }
        let result = match result {
            Ok(result) => result,
            Err(SubprocessError::Interrupted { .. }) => return Ok(TurnCompletion::Exit),
            Err(e) => {
                self.warn(format!("chat turn failed: {e}"));
                return Ok(TurnCompletion::Failed);
            }
        };
        self.print_rule();
        let costs = &result.stream_result.costs;
        match settled_reply(turn_reply(&result), self.gate.take_denied()) {
            Ok(reply) => {
                if !logged_before_reply(trigger) {
                    self.append_logged(trigger, &texts.logged)?;
                }
                reply
                    .rows()
                    .iter()
                    .try_for_each(|(role, text)| self.store.append(*role, text))?;
                *locked(&self.seen_len) = self.store.log_len().ok();
                let (suggestion, notice) = match &reply {
                    Reply::Text(text) => {
                        let next = from_reply(text);
                        stage::check_next_step(&self.store, &(self.status)(), next.clone())
                            .unwrap_or_else(|e| {
                                self.warn(format!("Failed to check the Next step: {e}"));
                                (next.map(Suggestion::Open), None)
                            })
                    }
                    Reply::Denied(_) => (None, None),
                };
                if let Some(notice) = notice {
                    self.warn(notice);
                }
                if let Some(suggestion) = suggestion {
                    self.suggestions.set(suggestion);
                }
                self.warn_if_err(
                    spawn_nap(self.exe.as_deref(), &self.store_dir, &self.run),
                    "Failed to start chat memory nap",
                );
                self.warn_if_err(
                    spawn_tag(self.exe.as_deref(), &self.store_dir, &self.run),
                    "Failed to start chat entry tagging",
                );
                if let Some(reason) = reset_reason(&self.reset_limits, process_turns, costs) {
                    if locked(&self.session).take().is_some() {
                        *locked(&self.reset) = Some(reason);
                    }
                }
                Ok(match reply {
                    Reply::Text(_) => TurnCompletion::Replied,
                    Reply::Denied(_) => TurnCompletion::Denied,
                })
            }
            Err(none) => {
                self.drop_session(none.reset_reason());
                self.warn(none.message());
                Ok(match none {
                    NoReply::ContextFull | NoReply::ErrorExit { .. } => TurnCompletion::Failed,
                    NoReply::NoText { .. } => TurnCompletion::NoReply,
                })
            }
        }
    }

    fn ensure_runtime(&self) -> io::Result<()> {
        ensure_runtime_files(&self.runtime_files, &self.skills, Some(&self.socket))
    }

    fn record_try(&self, trigger: Trigger, send_it_run: Option<&SendItRunId>, tried: &Tried) {
        let Tried {
            result,
            launch,
            ran,
        } = tried;
        let process_turns = next_process_turns(
            *ran,
            launch.is_some(),
            self.process_turns.load(Ordering::SeqCst),
        );
        self.process_turns.store(process_turns, Ordering::SeqCst);
        let identity = {
            let mut held = locked(&self.identity);
            *held = carry_metadata(&held, launch.is_some(), &turn_metadata(result));
            held.clone()
        };
        let at = chrono::Utc::now().to_rfc3339();
        let caps = self.backend.capabilities();
        let usage = recorded(result).and_then(|turn| {
            usage_record(
                CallSite::Turn { trigger },
                at.clone(),
                &turn.stream_result.costs,
                &identity,
                &caps,
            )
            .map(|record| (turn, record))
        });
        self.note_timing(|held| {
            held.with_model_ms(
                usage
                    .as_ref()
                    .and_then(|(turn, _)| turn.stream_result.costs.duration_ms),
            )
        });
        let Some((turn, mut record)) = usage else {
            return;
        };
        if let Some(spawned) = launch {
            record = record.with_view(view_stats(
                &[
                    spawned.split.older.as_slice(),
                    spawned.split.middle.as_slice(),
                    spawned.split.tail.as_slice(),
                ]
                .concat(),
            ));
        }
        let provider = provider(ProviderId::Anthropic);
        let record = record
            .with_turn_cost(turn.logged_before)
            .with_list_price(&Pricing {
                provider: provider.as_ref(),
                overrides: &self.prices,
            })
            .with_process_turn(process_turns)
            .with_request_at(turn.request_at.map(|at| at.to_rfc3339()))
            .with_reset(launch.as_ref().and_then(|spawned| spawned.reset))
            .with_run(Some(self.run.to_string()))
            .with_store(Some(usage_store(&self.store_dir)))
            .with_send_it_run(send_it_run.cloned());
        self.warn_if_err(
            ledger::record(&usage_path(), &record),
            "Failed to record chat usage",
        );
        *locked(&self.last_cost_usd) = record.cost_usd();
        let subagents = subagent_records(&at, &turn.stream_result.costs, &identity, &caps)
            .into_iter()
            .map(|row| {
                row.with_run(Some(self.run.to_string()))
                    .with_store(Some(usage_store(&self.store_dir)))
                    .with_send_it_run(send_it_run.cloned())
            });
        self.warn_if_err(
            ledger::record_all(&usage_path(), subagents),
            "Failed to record subagent usage",
        );
    }

    fn attempt(
        &self,
        reused: Option<Box<dyn ChatSession>>,
        pre_log_len: Option<usize>,
        input: &TurnInput,
        launch: &mut Option<Launch>,
    ) -> (
        Option<Box<dyn ChatSession>>,
        Result<StreamingSubprocessResult, SubprocessError>,
        bool,
    ) {
        if let Err(e) = self.ensure_runtime() {
            return (reused, Err(e.into()), false);
        }
        let was_reused = reused.is_some();
        let started = match reused {
            Some(live) => Ok(live),
            None => self.start(pre_log_len, input, launch),
        };
        let (session, result, ran) = match started {
            Err(e) => (None, Err(e), false),
            Ok(mut live) => {
                let prompt = launch
                    .as_ref()
                    .map_or(input.live, |spawned| spawned.first_prompt.as_str());
                let result = live.turn(prompt, input.cancel);
                (Some(live), result, true)
            }
        };
        if relaunch(was_reused, &result) {
            drop(session);
            self.note_reset(ResetReason::Restart);
            return self.attempt(None, pre_log_len, input, launch);
        }
        (session, result, ran)
    }

    fn start(
        &self,
        pre_log_len: Option<usize>,
        input: &TurnInput,
        launch: &mut Option<Launch>,
    ) -> Result<Box<dyn ChatSession>, SubprocessError> {
        let mut spawned = self.launch(pre_log_len, input)?;
        let io = TurnIo {
            sink: Arc::clone(&self.sink),
            gate: Some(Arc::clone(&self.gate)),
            show_tools: self.show_tools,
            terminated: self.terminated,
        };
        let live = self.backend.spawn(
            &ChatLaunch {
                store_dir: &self.store_dir,
                system: spawned.system.as_str(),
            },
            &io,
        )?;
        spawned.reset = locked(&self.reset).take();
        *launch = Some(spawned);
        Ok(live)
    }

    fn launch(
        &self,
        pre_log_len: Option<usize>,
        input: &TurnInput,
    ) -> Result<Launch, SubprocessError> {
        let waited_from = Instant::now();
        let loaded = self.store.load_after_nap(NAP_WAIT_LIMIT, || {
            self.sink.emit(TurnEvent::Busy(Wait::Memory));
        });
        self.sink.emit(TurnEvent::Idle);
        self.note_timing(|held| held.with_memory_wait(waited_from.elapsed()));
        let (mut entries, tree, wait) = loaded?;
        if wait == NapWait::Capped {
            self.warn("chat memory is still napping; this session starts with older summaries");
        }
        if let Some(len) = pre_log_len {
            entries.truncate(len);
        }
        let split = split_view(&entries, &tree, VIEW_LINES, self.recent_history_tokens);
        let split = match &self.fork {
            Some(fork) => fork_view(fork, split)?,
            None => split,
        };
        let opening = self.backend.opening_memory(&split).render(
            &self.custom_prompt,
            self.reply_display,
            &self.capabilities,
        );
        let first_prompt = turn_prompt(opening.history.as_slice(), input.stage, input.sent);
        let system = opening.system;
        Ok(Launch {
            system,
            split,
            first_prompt,
            reset: None,
        })
    }

    fn append_logged(&self, trigger: Trigger, logged: &[String]) -> io::Result<()> {
        trigger_entries(trigger, logged)
            .iter()
            .try_for_each(|(role, text)| self.store.append(*role, text))
    }
}

fn relaunch<T>(reused: bool, result: &Result<T, SubprocessError>) -> bool {
    reused
        && matches!(
            result,
            Err(SubprocessError::Stale | SubprocessError::LeftoverResult)
        )
}

fn turn_metadata(result: &Result<StreamingSubprocessResult, SubprocessError>) -> IterationMetadata {
    recorded(result).map_or_else(IterationMetadata::new, |turn| {
        turn.stream_result.metadata.clone()
    })
}

fn next_process_turns(ran: bool, launched: bool, current: u64) -> u64 {
    match (ran, launched) {
        (false, _) => current,
        (true, true) => 1,
        (true, false) => current + 1,
    }
}

fn keeps_session(end: &TurnEnd) -> bool {
    !matches!(end, TurnEnd::Cancelled)
}

fn stopped(cancel: &CancelToken, terminated: fn() -> bool) -> bool {
    cancel.is_cancelled() || terminated()
}

#[cfg(test)]
mod tests;
