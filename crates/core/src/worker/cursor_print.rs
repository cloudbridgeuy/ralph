use super::transcript_usage::ModelUsage;
use super::verify::CheckResult;
use super::{Action, ThreadSignal, TurnEnd, REPORT_REMINDER, SERVER_NAME};
use crate::chat_memory::{worker_usage_record, CallReply, CallSite, LedgerRow};
use crate::stream::blocks::StreamProcessorResult;
use crate::stream::result_is_error;
use crate::wire::usage::{CacheTier, CacheWrite, Usage};
use crate::worker_costs::long_prompt_call;
use serde_json::{json, Value};
use std::path::Path;

const HARNESS: &str = "cursor";

#[cfg(test)]
mod fixtures_tests;
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrintEvent {
    Init(String),
    Activity,
    Result {
        end: TurnEnd,
        usage: Option<ModelUsage>,
    },
    Ignored,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitOutcome {
    Ended,
    Interrupted,
    ProcessGone,
}

#[derive(Clone, Copy)]
pub struct PrintArgs<'a> {
    pub workspace: &'a Path,
    pub model: &'a str,
    pub resume: Option<&'a str>,
    pub sandbox: bool,
}

pub fn print_args(options: &PrintArgs) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--trust",
        "--approve-mcps",
        "--workspace",
    ]
    .map(String::from)
    .into();
    args.push(options.workspace.display().to_string());
    args.extend(["--model".to_string(), options.model.to_string()]);
    if let Some(chat) = options.resume {
        args.extend(["--resume".to_string(), chat.to_string()]);
    }
    if options.sandbox {
        args.extend(["--sandbox".to_string(), "enabled".to_string()]);
    }
    args.push("--force".to_string());
    args
}

pub fn decode_print_line(line: &str, model: &str) -> PrintEvent {
    let Ok(value) = serde_json::from_str::<Value>(line.trim()) else {
        return PrintEvent::Ignored;
    };
    match (value["type"].as_str(), value["subtype"].as_str()) {
        (Some("system"), Some("init")) => value["session_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map_or(PrintEvent::Ignored, |id| PrintEvent::Init(id.to_string())),
        (Some("assistant"), _) | (Some("tool_call"), Some("started" | "completed")) => {
            PrintEvent::Activity
        }
        (Some("result"), _) => PrintEvent::Result {
            end: turn_end(line, &value),
            usage: map_print_usage(&value["usage"], model),
        },
        _ => PrintEvent::Ignored,
    }
}

fn turn_end(line: &str, result: &Value) -> TurnEnd {
    if result_is_error(line) != Some(true) {
        return TurnEnd::Succeeded;
    }
    let message = result["result"]
        .as_str()
        .or(result["subtype"].as_str())
        .unwrap_or("cursor turn failed");
    TurnEnd::Failed {
        message: message.to_string(),
        transient: false,
    }
}

pub fn print_turn_signals(reported: bool, end: TurnEnd) -> Vec<ThreadSignal> {
    reported
        .then_some(ThreadSignal::Reported)
        .into_iter()
        .chain([ThreadSignal::TurnEnded(end)])
        .collect()
}

pub fn print_action_note(action: &Action) -> Option<String> {
    match action {
        Action::Start(text) => Some(format!(
            "start prompt_bytes={} reminder={}",
            text.len(),
            text == REPORT_REMINDER
        )),
        Action::MarkUnreported => Some("mark-unreported".to_string()),
        Action::PostFailure(problem) => Some(format!("post-failure {problem}")),
        _ => None,
    }
}

pub fn print_end_note(outcome: Option<ExitOutcome>, end: &TurnEnd, reported: bool) -> String {
    let exit = outcome.map_or("NotRun".to_string(), |outcome| format!("{outcome:?}"));
    format!("end exit={exit} end={end:?} reported={reported}")
}

pub fn print_spawn_note(call: u64, chat: Option<&str>) -> String {
    format!("spawn call={call} chat={}", chat.unwrap_or("-"))
}

pub fn exit_outcome(saw_result: bool, sigint_sent: bool) -> ExitOutcome {
    match (saw_result, sigint_sent) {
        (true, _) => ExitOutcome::Ended,
        (false, true) => ExitOutcome::Interrupted,
        (false, false) => ExitOutcome::ProcessGone,
    }
}

pub fn map_print_usage(usage: &Value, model: &str) -> Option<ModelUsage> {
    let count = |key: &str| usage[key].as_u64();
    let (input, output) = (count("inputTokens")?, count("outputTokens")?);
    let (read, write) = (count("cacheReadTokens")?, count("cacheWriteTokens")?);
    let usage = Usage {
        input_uncached: input,
        cache_read: read,
        cache_writes: if write > 0 {
            vec![CacheWrite {
                tier: CacheTier::Unspecified,
                tokens: write,
            }]
        } else {
            Vec::new()
        },
        output,
        reasoning: None,
        other: Vec::new(),
    };
    Some(ModelUsage {
        model: model.to_string(),
        long_prompt: long_prompt_call(model, &usage),
        usage,
    })
}

pub fn print_usage_record(
    kind: CallSite,
    at: String,
    chat: Option<String>,
    usage: &ModelUsage,
) -> LedgerRow {
    worker_usage_record(kind, at, chat, HARNESS, usage)
}

pub struct PrintVerify {
    pub prompt: CheckResult,
    pub usage: Option<ModelUsage>,
}

pub fn print_verify(lines: &[String], model: &str) -> PrintVerify {
    let result = lines
        .iter()
        .find_map(|line| match decode_print_line(line, model) {
            PrintEvent::Result { end, usage } => Some((end, usage)),
            _ => None,
        });
    match result {
        Some((TurnEnd::Failed { message, .. }, _)) => PrintVerify {
            prompt: CheckResult::fail("print prompt", message),
            usage: None,
        },
        Some((_, usage)) => PrintVerify {
            prompt: CheckResult::pass("print prompt", "the print-mode turn succeeded"),
            usage,
        },
        None => PrintVerify {
            prompt: CheckResult::fail("print prompt", "the cursor agent sent no result"),
            usage: None,
        },
    }
}

pub fn turn_end_for(outcome: ExitOutcome, result: Option<TurnEnd>) -> TurnEnd {
    match (outcome, result) {
        (ExitOutcome::Interrupted, _) => TurnEnd::Interrupted,
        (_, Some(end)) => end,
        (_, None) => TurnEnd::Failed {
            message: "the cursor agent exited without a result".to_string(),
            transient: false,
        },
    }
}

pub fn next_chat(current: Option<&str>, event: &PrintEvent) -> Option<String> {
    match (current, event) {
        (_, PrintEvent::Init(chat)) => Some(chat.clone()),
        (current, _) => current.map(str::to_string),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrintShot {
    pub text: Option<String>,
    pub failed: Option<String>,
    pub tool_calls: bool,
    pub usage: Option<ModelUsage>,
    pub model: Option<String>,
}

pub fn print_shot(lines: &[String], model: &str) -> PrintShot {
    let mut shot = PrintShot::default();
    let mut model = model.to_string();
    for line in lines {
        let Ok(value) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if let Some(name) = init_model(&value) {
            model = name.to_string();
            shot.model = Some(model.clone());
        }
        shot.tool_calls |= value["type"] == "tool_call";
        if let PrintEvent::Result { end, usage } = decode_print_line(line, &model) {
            match end {
                TurnEnd::Failed { message, .. } => shot.failed = Some(message),
                _ => shot.text = value["result"].as_str().map(str::to_string),
            }
            shot.usage = usage;
        }
    }
    shot
}

fn init_model(value: &Value) -> Option<&str> {
    (value["type"] == "system" && value["subtype"] == "init")
        .then(|| value["model"].as_str().map(str::trim))
        .flatten()
        .filter(|name| !name.is_empty())
}

pub struct PrintStream {
    model: String,
    lines: Vec<String>,
    ended: bool,
}

impl PrintStream {
    pub fn new(model: &str) -> Self {
        Self {
            model: model.to_string(),
            lines: Vec::new(),
            ended: false,
        }
    }

    pub fn observe(&mut self, line: &str) {
        self.ended |= matches!(
            decode_print_line(line, &self.model),
            PrintEvent::Result { .. }
        );
        self.lines.push(line.to_string());
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    pub fn finish(self) -> (StreamProcessorResult, Option<String>) {
        let shot = print_shot(&self.lines, &self.model);
        let diagnostic = cursor_reply_text(&shot).err();
        let result = StreamProcessorResult {
            print: Some(shot),
            ..Default::default()
        };
        (result, diagnostic)
    }
}

pub fn memory_print_args(workspace: &Path, model: &str) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--trust",
        "--mode",
        "ask",
        "--workspace",
    ]
    .map(String::from)
    .into();
    args.push(workspace.display().to_string());
    args.extend(["--model".to_string(), model.to_string()]);
    args
}

pub fn cursor_tag_reply(shot: &PrintShot, terminated: bool) -> Result<CallReply, String> {
    if terminated {
        return Err("tagging was interrupted".to_string());
    }
    let text = cursor_reply_text(shot)?;
    Ok(if shot.tool_calls {
        CallReply {
            text: String::new(),
            exited_ok: false,
        }
    } else {
        CallReply {
            text,
            exited_ok: true,
        }
    })
}

pub fn cursor_nap_reply(shot: &PrintShot) -> Result<String, String> {
    if shot.tool_calls {
        return Err("the cursor agent called a tool during the memory pass".to_string());
    }
    cursor_reply_text(shot)
}

fn cursor_reply_text(shot: &PrintShot) -> Result<String, String> {
    if let Some(message) = &shot.failed {
        return Err(message.clone());
    }
    shot.text
        .as_deref()
        .map(|text| text.trim().to_string())
        .ok_or_else(|| "the cursor agent sent no result".to_string())
}

pub fn print_model(model: Option<&str>) -> &str {
    model.unwrap_or("auto")
}

pub fn cursor_mcp_json(existing: Option<&str>, server: &Value) -> String {
    let mut config = existing
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    if !config["mcpServers"].is_object() {
        config["mcpServers"] = json!({});
    }
    config["mcpServers"][SERVER_NAME] = server.clone();
    config.to_string()
}
