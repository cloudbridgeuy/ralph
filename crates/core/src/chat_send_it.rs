use crate::chat_help::{wrap, Command};
use crate::chat_spec::Keyword;
use crate::inbox_alert::{Alert, AlertConfig};
use crate::program_status::{Kind, Report as ProgramReport, State};
use crate::watch::{
    describe, watch_id, WatchKind, WatchOutcome, WatchSpec, NO_OUTPUT, OUTPUT_HEADER,
};
use crate::worker::{hex_encode, HarnessId, Report, Sender, WorkerId};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use unicode_width::UnicodeWidthStr;

mod approval;
mod drive;
mod end_block;
mod render;
pub mod template;

pub use approval::{approval_refusal, Approval, Refusal, Signing, Trust};
pub use drive::*;
pub use end_block::*;
pub use render::*;

pub const DEFAULT_JUDGE_ROUNDS: u32 = 2;
pub const STEP_RESULT: &str = "step_result";

pub fn is_step_result_tool(name: &crate::stream::ToolName) -> bool {
    match name {
        crate::stream::ToolName::Mcp { tool, .. } => tool.rsplit("__").next() == Some(STEP_RESULT),
        crate::stream::ToolName::Other(raw) => raw.rsplit("__").next() == Some(STEP_RESULT),
        crate::stream::ToolName::Builtin(_) => false,
    }
}
pub const STEP_RESULT_MAX_CHARS: usize = 300;
const NO_STEP_RESULT: &str = "the judge turn made no step_result call";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepResult {
    pub met: bool,
    pub evidence: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VerifyMode {
    Off,
    #[default]
    Observe,
    Enforce,
}

impl std::str::FromStr for VerifyMode {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text.trim() {
            "off" => Ok(VerifyMode::Off),
            "observe" => Ok(VerifyMode::Observe),
            "enforce" => Ok(VerifyMode::Enforce),
            other => Err(format!("{other:?} is not off, observe or enforce")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Criterion {
    WorkerDone {
        worker: WorkerId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        verify: Option<String>,
    },
    WatchPasses {
        command: String,
    },
    CheckPasses {
        command: String,
    },
    Judge {
        question: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    Spawn { harness: HarnessId },
    Reply,
    Close,
    Watch,
    Merge,
    Push,
    Pr,
    LinearWrite,
    PaidRun { max_usd: f64 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Grant {
    TurnCap { turns: u32 },
    CostCap { usd: f64 },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub task: String,
    pub criterion: Criterion,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunPlan {
    pub goal: String,
    pub steps: Vec<Step>,
    pub allowed: Vec<Action>,
    pub grants: Vec<Grant>,
    pub limits: Limits,
    pub judge_rounds: u32,
}

#[derive(Serialize, Deserialize)]
struct RawPlan {
    goal: String,
    steps: Vec<RawStep>,
    #[serde(default)]
    allowed: Vec<Action>,
    #[serde(default)]
    grants: Vec<Grant>,
    #[serde(default)]
    caps: RawCaps,
}

#[derive(Serialize, Deserialize)]
struct RawStep {
    #[serde(rename = "do")]
    task: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    criterion: Option<Criterion>,
}

#[derive(Serialize, Deserialize, Default)]
struct RawCaps {
    #[serde(skip_serializing_if = "Option::is_none")]
    turns: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    judge_rounds: Option<u32>,
}

impl From<&RunPlan> for RawPlan {
    fn from(plan: &RunPlan) -> Self {
        RawPlan {
            goal: plan.goal.clone(),
            steps: plan
                .steps
                .iter()
                .map(|step| RawStep {
                    task: step.task.clone(),
                    criterion: Some(step.criterion.clone()),
                })
                .collect(),
            allowed: plan.allowed.clone(),
            grants: plan.grants.clone(),
            caps: RawCaps {
                turns: Some(plan.limits.max_turns),
                usd: Some(plan.limits.max_usd),
                judge_rounds: Some(plan.judge_rounds),
            },
        }
    }
}

fn parse_step(number: usize, step: RawStep) -> Result<Step, String> {
    let task = step.task.trim();
    if task.is_empty() {
        return Err(format!("Step {number} is empty. Say what the step does."));
    }
    let criterion = step.criterion.ok_or_else(|| {
        format!("Step {number} has no exit criterion. Give each step a check ralph can measure.")
    })?;
    let criterion = match criterion {
        Criterion::WorkerDone {
            worker,
            verify: Some(command),
        } => {
            let command = command.trim();
            if command.is_empty() {
                return Err(format!(
                    "Step {number} has an empty verify command. Give a command that exits 0, or drop verify."
                ));
            }
            Criterion::WorkerDone {
                worker,
                verify: Some(command.to_string()),
            }
        }
        other => other,
    };
    Ok(Step {
        task: task.to_string(),
        criterion,
    })
}

fn refuse_stray_verify(number: usize, args: &Value) -> Result<(), String> {
    let criterion = args
        .get("steps")
        .and_then(Value::as_array)
        .and_then(|steps| steps.get(number - 1))
        .and_then(|step| step.get("criterion"));
    let Some(criterion) = criterion else {
        return Ok(());
    };
    let has_verify = criterion
        .get("verify")
        .is_some_and(|verify| !verify.is_null());
    let kind = criterion.get("kind").and_then(Value::as_str);
    if has_verify && kind != Some("worker_done") {
        return Err(format!("Step {number}: verify is only for worker_done"));
    }
    Ok(())
}

pub fn parse_run(args: &Value, defaults: Limits) -> Result<RunPlan, String> {
    let raw =
        RawPlan::deserialize(args).map_err(|error| format!("Run plan is malformed: {error}."))?;
    let goal = raw.goal.trim();
    if goal.is_empty() {
        return Err("Run plan has no goal. Say what the run delivers.".to_string());
    }
    if raw.steps.is_empty() {
        return Err("Run plan has no steps. List the steps in order.".to_string());
    }
    let steps = raw
        .steps
        .into_iter()
        .enumerate()
        .map(|(index, step)| {
            let number = index + 1;
            let parsed = parse_step(number, step)?;
            refuse_stray_verify(number, args)?;
            Ok(parsed)
        })
        .collect::<Result<Vec<_>, String>>()?;
    let limits = Limits {
        max_turns: raw.caps.turns.unwrap_or(defaults.max_turns),
        max_usd: raw.caps.usd.unwrap_or(defaults.max_usd),
        verify: defaults.verify,
    };
    let judge_rounds = raw.caps.judge_rounds.unwrap_or(DEFAULT_JUDGE_ROUNDS);
    if limits.max_turns == 0
        || judge_rounds == 0
        || limits.max_usd.is_nan()
        || limits.max_usd <= 0.0
    {
        return Err("Run plan caps must be positive.".to_string());
    }
    Ok(RunPlan {
        goal: goal.to_string(),
        steps,
        allowed: raw.allowed,
        grants: raw.grants,
        limits,
        judge_rounds,
    })
}

const RUN_BY_RALPH_NOTE: &str = "ralph runs this check alone: put any work in an earlier step";
const RUN_BY_RALPH_RULE: &str = "A watch_passes or check_passes step is run by ralph alone, with no model turn: put any work it needs in an earlier step.";

const CRITERION_PREFERENCE: &str = "Prefer check_passes or watch_passes: ralph runs them for $0. Use judge only as a fallback: it costs one model turn per round.";

impl Criterion {
    fn runs_in_ralph(&self) -> bool {
        matches!(
            self,
            Criterion::WatchPasses { .. } | Criterion::CheckPasses { .. }
        )
    }

    fn label(&self) -> String {
        match self {
            Criterion::WorkerDone {
                worker,
                verify: None,
            } => format!("worker {worker} reports done"),
            Criterion::WorkerDone {
                worker,
                verify: Some(command),
            } => format!("worker {worker} reports done, then `{command}` exits 0"),
            Criterion::WatchPasses { command } => format!("watch `{command}` exits 0"),
            Criterion::CheckPasses { command } => format!("`{command}` exits 0"),
            Criterion::Judge { question } => format!("judged: {question}"),
        }
    }
}

impl Action {
    const KINDS: [Action; 9] = [
        Action::Spawn {
            harness: HarnessId::Codex,
        },
        Action::Reply,
        Action::Close,
        Action::Watch,
        Action::Merge,
        Action::Push,
        Action::Pr,
        Action::LinearWrite,
        Action::PaidRun { max_usd: 0.0 },
    ];

    fn kind_label(&self) -> &'static str {
        match self {
            Action::Spawn { .. } => "spawn workers",
            Action::Reply => "reply to workers",
            Action::Close => "close workers",
            Action::Watch => "start watches",
            Action::Merge => "merge",
            Action::Push => "push",
            Action::Pr => "open PRs",
            Action::LinearWrite => "write to Linear",
            Action::PaidRun { .. } => "paid runs",
        }
    }

    fn label(&self) -> String {
        match self {
            Action::Spawn { harness } => format!("spawn {} workers", harness.as_str()),
            Action::Reply => "reply to workers".to_string(),
            Action::Close => "close workers".to_string(),
            Action::Watch => "start watches".to_string(),
            Action::Merge => "merge".to_string(),
            Action::Push => "push".to_string(),
            Action::Pr => "open PRs".to_string(),
            Action::LinearWrite => "write to Linear".to_string(),
            Action::PaidRun { max_usd } => format!("paid runs up to ${max_usd:.2}"),
        }
    }
}

impl Grant {
    fn label(&self) -> String {
        match self {
            Grant::TurnCap { turns } => format!("raise the turn cap to {turns}"),
            Grant::CostCap { usd } => format!("raise the cost cap to ${usd:.2}"),
        }
    }
}

const JUDGE_ONLY_WARNING: &str = "Warning: every step uses a judge. A judge costs one model turn per round. Prefer check_passes or watch_passes: ralph runs them for $0.";

pub fn plan_warnings(plan: &RunPlan) -> Vec<String> {
    let may_reply = plan.allowed.contains(&Action::Reply);
    let judge_only = !plan.steps.is_empty()
        && plan
            .steps
            .iter()
            .all(|step| matches!(step.criterion, Criterion::Judge { .. }));
    plan.steps
        .iter()
        .enumerate()
        .filter_map(|(index, step)| match &step.criterion {
            Criterion::WorkerDone { worker, .. } if !may_reply => Some(format!(
                "Warning: step {} waits for worker {worker}, but the plan does not allow `reply`. A question from that worker stops the run.",
                index + 1
            )),
            _ => None,
        })
        .chain(judge_only.then(|| JUDGE_ONLY_WARNING.to_string()))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendItSub {
    Edit,
    Go,
    Status,
    Off,
    Templates,
    Save,
}

impl Keyword for SendItSub {
    const ALL: &'static [Self] = &[
        SendItSub::Edit,
        SendItSub::Go,
        SendItSub::Status,
        SendItSub::Off,
        SendItSub::Templates,
        SendItSub::Save,
    ];

    fn word(self) -> &'static str {
        match self {
            SendItSub::Edit => "edit",
            SendItSub::Go => "go",
            SendItSub::Status => "status",
            SendItSub::Off => "off",
            SendItSub::Templates => "templates",
            SendItSub::Save => "save",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SendItCommand {
    Usage,
    Propose(String),
    Edit,
    Go,
    Status,
    Off,
    Save {
        name: String,
        ticket: Option<String>,
    },
    Templates,
}

pub fn parse_send_it_args(args: &str) -> SendItCommand {
    let text = args.trim();
    let words: Vec<&str> = text.split_whitespace().collect();
    let Some((word, rest)) = words.split_first() else {
        return SendItCommand::Usage;
    };
    match (SendItSub::parse(word), rest) {
        (Some(SendItSub::Edit), []) => SendItCommand::Edit,
        (Some(SendItSub::Go), []) => SendItCommand::Go,
        (Some(SendItSub::Status), []) => SendItCommand::Status,
        (Some(SendItSub::Off), []) => SendItCommand::Off,
        (Some(SendItSub::Templates), []) => SendItCommand::Templates,
        (Some(SendItSub::Save), [name] | [name, _]) => SendItCommand::Save {
            name: name.to_string(),
            ticket: rest.get(1).map(|ticket| ticket.to_string()),
        },
        (
            Some(
                SendItSub::Edit
                | SendItSub::Go
                | SendItSub::Status
                | SendItSub::Off
                | SendItSub::Templates
                | SendItSub::Save,
            )
            | None,
            _,
        ) => SendItCommand::Propose(text.to_string()),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunFile {
    pub plan: RunPlan,
    pub approved: Option<Approval>,
    pub stopped: Option<Stopped>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stopped {
    pub step: usize,
    pub hash: String,
}

const APPROVED_KEY: &str = "approved";
const STOPPED_KEY: &str = "stopped";
const HASH_BYTES: usize = 6;

fn full_hash(plan: &RunPlan) -> String {
    let canonical = serde_json::to_string(&RawPlan::from(plan)).unwrap_or_default();
    hex_encode(&Sha256::digest(canonical.as_bytes()))
}

pub fn plan_hash(plan: &RunPlan) -> String {
    full_hash(plan).chars().take(HASH_BYTES * 2).collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SendItRunId(String);

impl SendItRunId {
    pub fn of(plan_hash: &str, approval: &Approval) -> SendItRunId {
        SendItRunId(format!("{plan_hash}@{}", approval.at))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl RunFile {
    pub fn is_approved(&self, trust: Trust) -> bool {
        approval::verify(self.approved.as_ref(), &self.plan, trust).is_ok()
    }
}

pub fn read_run(text: &str, defaults: Limits) -> Result<RunFile, String> {
    let malformed = |error: String| format!("run.toml is malformed: {}", error.trim());
    let table: toml::Table = toml::from_str(text).map_err(|e| malformed(e.to_string()))?;
    let value = serde_json::to_value(table).map_err(|e| malformed(e.to_string()))?;
    Ok(RunFile {
        plan: parse_run(&value, defaults)?,
        approved: value
            .get(APPROVED_KEY)
            .map(|record| Approval::deserialize(record).unwrap_or_default()),
        stopped: value
            .get(STOPPED_KEY)
            .and_then(|stopped| Stopped::deserialize(stopped).ok()),
    })
}

pub fn write_run(file: &RunFile) -> Result<String, String> {
    let unwritable = |error: String| format!("Could not write run.toml: {error}");
    let mut value =
        serde_json::to_value(RawPlan::from(&file.plan)).map_err(|e| unwritable(e.to_string()))?;
    let signed = file
        .approved
        .as_ref()
        .filter(|approval| !approval.is_unsigned());
    if let (Some(fields), Some(approval)) = (value.as_object_mut(), signed) {
        fields.insert(APPROVED_KEY.to_string(), json!(approval));
    }
    if let (Some(fields), Some(stopped)) = (value.as_object_mut(), &file.stopped) {
        fields.insert(STOPPED_KEY.to_string(), json!(stopped));
    }
    toml::to_string(&value).map_err(|e| unwritable(e.to_string()))
}

pub fn approve(
    file: &RunFile,
    shown: Option<&str>,
    typed_at_prompt: bool,
    signing: &Signing,
) -> Result<RunFile, String> {
    let hash = plan_hash(&file.plan);
    if !typed_at_prompt {
        return Err("/send-it go counts only when you type it at the prompt.".to_string());
    }
    if shown != Some(hash.as_str()) && resume_step(file).is_none() {
        return Err(format!(
            "Plan {hash} is not the plan on screen. Show it with /send-it status, then type /send-it go."
        ));
    }
    Ok(RunFile {
        approved: Some(Approval::sign(signing, &file.plan)?),
        ..file.clone()
    })
}

pub fn stop_file(file: &RunFile, hash: &str, stopped_at: Option<usize>) -> Option<RunFile> {
    (file.approved.is_some() && plan_hash(&file.plan) == hash).then(|| RunFile {
        plan: file.plan.clone(),
        approved: None,
        stopped: stopped_at.map(|step| Stopped {
            step,
            hash: hash.to_string(),
        }),
    })
}

fn resume_step(file: &RunFile) -> Option<usize> {
    let hash = plan_hash(&file.plan);
    file.stopped
        .as_ref()
        .filter(|stopped| stopped.hash == hash)
        .map(|stopped| stopped.step)
        .filter(|step| (1..=file.plan.steps.len()).contains(step))
}

fn hang_wrapped(line: &str, width: usize) -> String {
    let body = line.trim_start();
    let lead = &line[..line.len() - body.len()];
    match body.split_once(' ') {
        Some((marker, text)) if line.width() > width => {
            let hang = lead.width() + marker.width() + 1;
            let pad = " ".repeat(hang);
            wrap(text, width.saturating_sub(hang))
                .iter()
                .enumerate()
                .map(|(index, part)| match index {
                    0 => format!("{lead}{marker} {part}"),
                    _ => format!("{pad}{part}"),
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        _ => line.to_string(),
    }
}

pub fn propose_refusal(existing: Option<&RunFile>, trust: Trust) -> Option<String> {
    existing.filter(|file| file.is_approved(trust)).map(|file| {
        format!(
            "Plan {} is approved and active. Stop it with /send-it off first.",
            plan_hash(&file.plan)
        )
    })
}

pub fn propose_prompt(text: &str) -> String {
    format!(
        "/send-it: restate these instructions as a run plan. Call `propose_run` once with the plan, then stop. Do not start the work: ralph shows the plan and the person approves it with /send-it go. {RUN_BY_RALPH_RULE} {CRITERION_PREFERENCE}\n\n{text}"
    )
}

pub fn propose_run_tool() -> Value {
    json!({
        "name": "propose_run",
        "description": "Store the run plan for a /send-it request. Call it only for a /send-it request, once, and do not start the work. Give every step an exit criterion ralph can measure. ralph shows the plan; the person approves it by typing /send-it go.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "goal": {"type": "string", "description": "What the run delivers."},
                "steps": {
                    "type": "array",
                    "minItems": 1,
                    "items": {
                        "type": "object",
                        "properties": {
                            "do": {"type": "string", "description": "What the step does. Plan it so a check_passes or watch_passes command can prove it is done."},
                            "criterion": {
                                "type": "object",
                                "description": format!("Exit check. worker_done needs worker; watch_passes and check_passes need a command that exits 0; judge needs a question. {RUN_BY_RALPH_RULE} {CRITERION_PREFERENCE}"),
                                "properties": {
                                    "kind": {"type": "string", "enum": ["worker_done", "watch_passes", "check_passes", "judge"]},
                                    "worker": {"type": "string"},
                                    "verify": {"type": "string", "description": "Optional, worker_done only: a command that exits 0 to confirm the worker's claim."},
                                    "command": {"type": "string"},
                                    "question": {"type": "string"}
                                },
                                "required": ["kind"]
                            }
                        },
                        "required": ["do", "criterion"]
                    }
                },
                "allowed": {
                    "type": "array",
                    "description": "Actions the run may take. spawn needs harness; paid_run needs max_usd. A worker_done step needs reply, or a question from that worker stops the run.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "kind": {"type": "string", "enum": ["spawn", "reply", "close", "watch", "merge", "push", "pr", "linear_write", "paid_run"]},
                            "harness": {"type": "string"},
                            "max_usd": {"type": "number"}
                        },
                        "required": ["kind"]
                    }
                },
                "grants": {
                    "type": "array",
                    "description": "Limits the person pre-approves. turn_cap needs turns; cost_cap needs usd.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "kind": {"type": "string", "enum": ["turn_cap", "cost_cap"]},
                            "turns": {"type": "integer"},
                            "usd": {"type": "number"}
                        },
                        "required": ["kind"]
                    }
                },
                "caps": {
                    "type": "object",
                    "description": "Omit to take the configured defaults.",
                    "properties": {
                        "turns": {"type": "integer", "minimum": 1},
                        "usd": {"type": "number", "exclusiveMinimum": 0},
                        "judge_rounds": {"type": "integer", "minimum": 1}
                    }
                }
            },
            "required": ["goal", "steps"]
        }
    })
}

pub fn step_result_tool() -> Value {
    json!({
        "name": STEP_RESULT,
        "description": "Judge the current /send-it judge step. Call it once, only in a send-it judge turn, from what the chat already shows. ralph moves on when met is true and sends the step again with your evidence when it is false.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "met": {"type": "boolean", "description": "true only when the step question is answered yes."},
                "evidence": {"type": "string", "maxLength": STEP_RESULT_MAX_CHARS, "description": "One line: the fact that decides it, such as a commit, a test count or an open finding."}
            },
            "required": ["met", "evidence"]
        }
    })
}

pub fn parse_step_result(args: &Value) -> Result<StepResult, String> {
    let met = args
        .get("met")
        .and_then(Value::as_bool)
        .ok_or("Missing boolean argument 'met'.")?;
    let evidence = args
        .get("evidence")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or("Missing string argument 'evidence'.")?;
    if evidence.is_empty() {
        Err("The evidence is empty. Give the fact that decides the step.".to_string())
    } else if evidence.chars().any(char::is_control) {
        Err("The evidence must be one line.".to_string())
    } else if evidence.chars().count() > STEP_RESULT_MAX_CHARS {
        Err(format!(
            "The evidence is longer than {STEP_RESULT_MAX_CHARS} characters."
        ))
    } else {
        Ok(StepResult {
            met,
            evidence: evidence.to_string(),
        })
    }
}

const OFF_NOTICE: &str = "send-it off: the run stopped and its plan is deleted.";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub max_turns: u32,
    pub max_usd: f64,
    pub verify: VerifyMode,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Run {
    pub turns: u32,
    pub spent_usd: f64,
    pub unpriced: bool,
}

pub fn usage(defaults: &Limits) -> String {
    format!(
        "Usage: /send-it <instructions>. ralph restates them as numbered steps, each with an exit criterion, plus the actions the run may take; you approve once and the run needs no input. Default caps: {} turns, ${:.2}. Templates: /send-it save <name> [<ticket>], /send-it templates, /send-it <ticket> <name>.",
        defaults.max_turns, defaults.max_usd
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    TurnCap,
    CostCap,
    Unmet { step: usize },
    WorkerFlagged { worker: Sender, line: String },
    JudgeRounds { step: usize, evidence: String },
    CheckFailed { step: usize, detail: Option<String> },
    CheckNotStarted { step: usize, error: String },
    Off,
    PlanChanged(Option<Refusal>),
    NoReply,
    NeedsYou,
    TookOver,
    Refused { tool: String },
    WorkerExited { step: usize },
}

const DETAIL_LINES: usize = 3;
const DETAIL_CHARS: usize = 200;
const ELLIPSIS: &str = "...";
const LAST_OUTPUT: &str = "; last output: ";
const OUTPUT_JOIN: &str = " / ";

fn output_tail(text: &str) -> Option<String> {
    let output = text.split_once(OUTPUT_HEADER)?.1;
    let lines: Vec<&str> = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let tail = lines[lines.len().saturating_sub(DETAIL_LINES)..].join(OUTPUT_JOIN);
    let chars = tail.chars().count();
    if tail.is_empty() || tail == NO_OUTPUT {
        None
    } else if chars > DETAIL_CHARS {
        let keep = DETAIL_CHARS - ELLIPSIS.len();
        let kept: String = tail.chars().skip(chars - keep).collect();
        Some(format!("{ELLIPSIS}{kept}"))
    } else {
        Some(tail)
    }
}

pub fn check_detail(outcome: &WatchOutcome, report: Option<&Report>) -> String {
    let exit = describe(outcome);
    match report.and_then(|report| output_tail(&report.text)) {
        Some(tail) => format!("{exit}{LAST_OUTPUT}{tail}"),
        None => exit,
    }
}

fn because(refusal: Option<Refusal>) -> String {
    refusal.map_or_else(String::new, |refusal| format!(": {refusal}"))
}

impl StopReason {
    pub fn check_failed(step: usize) -> Self {
        StopReason::CheckFailed { step, detail: None }
    }

    pub fn notice(&self, run: &Run, kept: Option<&RunFile>) -> String {
        let why = match self {
            StopReason::Off => return OFF_NOTICE.to_string(),
            StopReason::TurnCap => format!("turn cap reached after {} turns", run.turns),
            StopReason::CostCap if run.unpriced => format!(
                "a turn had no list price, so spend is unknown after ${:.2}",
                run.spent_usd
            ),
            StopReason::CostCap => format!("cost cap reached at ${:.2}", run.spent_usd),
            StopReason::Unmet { step } => format!("step {step} missed its exit criterion"),
            StopReason::WorkerFlagged { worker, .. } => format!("worker {worker} needs you"),
            StopReason::JudgeRounds { step, evidence } => format!(
                "step {step} was still not met after the last judge round: {}",
                evidence.trim_end_matches('.')
            ),
            StopReason::CheckFailed { step, detail } => {
                let detail = detail.as_ref().map_or(String::new(), |detail| {
                    format!(" ({})", detail.trim_end_matches('.'))
                });
                format!("step {step} check did not exit 0{detail}")
            }
            StopReason::CheckNotStarted { step, error } => format!(
                "step {step} check could not start: {}",
                error.trim_end_matches('.')
            ),
            StopReason::PlanChanged(refusal) => format!(
                "the run plan changed or lost its approval{}",
                because(*refusal)
            ),
            StopReason::NoReply => "a turn ended without a reply".to_string(),
            StopReason::NeedsYou => "a schedule waits for your approval".to_string(),
            StopReason::TookOver => "you took over".to_string(),
            StopReason::Refused { tool } => format!("the plan does not allow `{tool}`"),
            StopReason::WorkerExited { step } => {
                format!("the worker of step {step} exited with no pending report")
            }
        };
        match kept.and_then(|file| Some((resume_step(file)?, file.plan.steps.len()))) {
            Some((step, steps)) => format!("send-it stopped at step {step}/{steps}: {why}."),
            None => format!("send-it stopped: {why}."),
        }
    }
}

pub fn judge_prompt(plan: &RunPlan, progress: Progress) -> Option<String> {
    let step = plan.steps.get(progress.step)?;
    let Criterion::Judge { question } = &step.criterion else {
        return None;
    };
    Some(format!(
        "[send-it {}/{}] /send-it judge: {question}\nAnswer from what this chat already shows and take no other actions. Call `{STEP_RESULT}` once with `met` and one line of `evidence`, then reply `met` or `not met` only.",
        progress.step + 1,
        plan.steps.len()
    ))
}

pub fn judge_echo(plan: &RunPlan, progress: Progress) -> String {
    format!(
        "send-it {}/{} · judge ...",
        progress.step + 1,
        plan.steps.len()
    )
}

pub fn done_notice(plan: &RunPlan, run: &Run) -> String {
    let steps = plan.steps.len();
    format!(
        "send-it done: {steps}/{steps} steps in {} turns, ${:.2}.",
        run.turns, run.spent_usd
    )
}

pub fn running_line(plan: &RunPlan, driving: &Driving) -> String {
    let limits = granted_limits(plan);
    format!(
        "Running: step {}/{}, {} of {} turns, ${:.2} of ${:.2}.",
        driving.progress.step + 1,
        plan.steps.len(),
        driving.run.turns,
        limits.max_turns,
        driving.run.spent_usd,
        limits.max_usd
    )
}

pub fn blocked_alert(notice: &str, config: &AlertConfig) -> Option<Alert> {
    (config.enabled() && config.terminal_status.is_none()).then(|| Alert {
        sound: config.sound,
        notification: config.notification.then(|| notice.to_string()),
    })
}

pub fn blocked_report(notice: &str) -> ProgramReport {
    ProgramReport {
        state: State::Blocked(Kind::Question),
        msg: Some(notice.to_string()),
    }
}

#[cfg(test)]
mod tests;
