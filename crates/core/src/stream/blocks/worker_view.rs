use crate::stream::{ModelName, ToolInvocation, ToolName};
use crate::worker::{self, Command, HarnessId, WorkPhase, WorkerId};
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerOp {
    Spawn,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseMode {
    Normal,
    Abandon,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Preview(String);

impl TryFrom<String> for Preview {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.trim().is_empty()
            || value.chars().any(char::is_control)
            || value.chars().count() > 120
        {
            return Err("invalid preview");
        }
        Ok(Self(value))
    }
}
impl fmt::Display for Preview {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct TicketKey(String);

impl TryFrom<String> for TicketKey {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        worker::is_ticket_key(&value)
            .then_some(Self(value))
            .ok_or("invalid ticket")
    }
}
impl fmt::Display for TicketKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn bounded_id<'de, D: Deserializer<'de>>(d: D) -> Result<WorkerId, D::Error> {
    let id = WorkerId::deserialize(d)?;
    if id.as_str().len() > 256 {
        return Err(serde::de::Error::custom("worker id too long"));
    }
    Ok(id)
}

fn parse_model(model: String) -> Result<ModelName, &'static str> {
    if model.len() > 256 || model.chars().any(char::is_control) {
        return Err("invalid model");
    }
    ModelName::parse(&model).ok_or("invalid model")
}

fn bounded_model<'de, D: Deserializer<'de>>(d: D) -> Result<Option<ModelName>, D::Error> {
    Option::<String>::deserialize(d)?
        .map(parse_model)
        .transpose()
        .map_err(serde::de::Error::custom)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkerCall {
    Spawn {
        #[serde(deserialize_with = "bounded_id")]
        id: WorkerId,
        harness: HarnessId,
        #[serde(deserialize_with = "bounded_model")]
        model: Option<ModelName>,
        phase: Option<WorkPhase>,
        task: Preview,
        ticket: Option<TicketKey>,
        repo: Option<Preview>,
        lane: Option<Preview>,
    },
    Close {
        #[serde(deserialize_with = "bounded_id")]
        id: WorkerId,
        mode: CloseMode,
    },
    Invalid {
        op: WorkerOp,
    },
}

pub fn worker_op(name: &ToolName) -> Option<WorkerOp> {
    if name.is_mcp(crate::chat_memory::SERVER_NAME, "spawn_worker") {
        Some(WorkerOp::Spawn)
    } else if name.is_mcp(crate::chat_memory::SERVER_NAME, "close_worker") {
        Some(WorkerOp::Close)
    } else {
        None
    }
}

fn preview(text: String) -> Result<Preview, &'static str> {
    let cleaned = crate::sanitize::strip_controls(&text);
    let joined = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let value = if joined.chars().count() > 120 {
        format!("{}…", joined.chars().take(119).collect::<String>())
    } else {
        joined
    };
    Preview::try_from(value)
}

fn project(command: Command) -> Option<WorkerCall> {
    let id = |s: String| (s.len() <= 256).then(|| WorkerId::parse(&s).ok()).flatten();
    match command {
        Command::Spawn {
            id: raw,
            harness,
            model,
            phase,
            task,
            ticket,
            repo,
            lane,
        } => Some(WorkerCall::Spawn {
            id: id(raw)?,
            harness,
            model: model.map(parse_model).transpose().ok()?,
            phase,
            task: preview(task).ok()?,
            ticket: ticket.map(TicketKey::try_from).transpose().ok()?,
            repo: repo.map(preview).transpose().ok()?,
            lane: lane.map(preview).transpose().ok()?,
        }),
        Command::Close { id: raw, abandon } => Some(WorkerCall::Close {
            id: id(raw)?,
            mode: if abandon {
                CloseMode::Abandon
            } else {
                CloseMode::Normal
            },
        }),
        _ => None,
    }
}

pub fn worker_call(invocation: &ToolInvocation) -> Option<WorkerCall> {
    let op = worker_op(&invocation.name)?;
    let name = match op {
        WorkerOp::Spawn => "spawn_worker",
        WorkerOp::Close => "close_worker",
    };
    Some(
        worker::parse_command(name, &invocation.input)
            .and_then(Result::ok)
            .and_then(project)
            .unwrap_or(WorkerCall::Invalid { op }),
    )
}
