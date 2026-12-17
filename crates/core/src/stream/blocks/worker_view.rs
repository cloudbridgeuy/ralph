use crate::stream::{ModelName, ToolInvocation, ToolName, ToolResult};
use crate::worker::{self, Command, HarnessId, TargetRequest, WorkPhase, WorkerId};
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

pub(super) fn parse_id(raw: &str) -> Option<WorkerId> {
    (raw.len() <= 256)
        .then(|| WorkerId::parse(raw).ok())
        .flatten()
}

pub(super) fn bounded_id<'de, D: Deserializer<'de>>(d: D) -> Result<WorkerId, D::Error> {
    let raw = String::deserialize(d)?;
    parse_id(&raw).ok_or_else(|| serde::de::Error::custom("invalid worker id"))
}

fn optional_id<'de, D: Deserializer<'de>>(d: D) -> Result<Option<WorkerId>, D::Error> {
    Option::<String>::deserialize(d)?
        .map(|raw| parse_id(&raw).ok_or_else(|| serde::de::Error::custom("invalid worker id")))
        .transpose()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerReply {
    pub op: WorkerOp,
    #[serde(deserialize_with = "optional_id")]
    pub id: Option<WorkerId>,
    pub content: Option<String>,
}

pub fn worker_reply(invocation: &ToolInvocation, result: &ToolResult) -> Option<WorkerReply> {
    Some(WorkerReply {
        op: worker_op(&invocation.name)?,
        id: invocation
            .input
            .get("id")
            .and_then(|id| id.as_str())
            .and_then(parse_id),
        content: result.output().map(str::to_string),
    })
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
        target: TargetRequest<Preview>,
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

pub(super) fn preview(text: String) -> Result<Preview, &'static str> {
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
    match command {
        Command::Spawn {
            id: raw,
            harness,
            model,
            phase,
            task,
            ticket,
            target,
        } => {
            let target = match target {
                TargetRequest::InPlace { dir } => TargetRequest::InPlace {
                    dir: dir.map(preview).transpose().ok()?,
                },
                TargetRequest::Auto { repo } => TargetRequest::Auto {
                    repo: repo.map(preview).transpose().ok()?,
                },
                TargetRequest::Lane { repo, lane } => TargetRequest::Lane {
                    repo: repo.map(preview).transpose().ok()?,
                    lane: preview(lane).ok()?,
                },
            };
            Some(WorkerCall::Spawn {
                id: parse_id(&raw)?,
                harness,
                model: model.map(parse_model).transpose().ok()?,
                phase,
                task: preview(task).ok()?,
                ticket: ticket.map(TicketKey::try_from).transpose().ok()?,
                target,
            })
        }
        Command::Close { id: raw, abandon } => Some(WorkerCall::Close {
            id: parse_id(&raw)?,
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
