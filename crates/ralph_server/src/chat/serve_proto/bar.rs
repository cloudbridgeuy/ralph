use ralph_core::chat_mute::Mute;
use ralph_core::chat_pair::PairFacts;
use ralph_core::chat_process::{Cache, Ctx, ProcessCell, ResetReason, SessionCost};
use ralph_core::chat_status::{ScheduleState, Status, WatchState, WorkerState};
use ralph_core::status_segments::Context;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BarLabel {
    pub name: String,
    pub thread: Option<String>,
    pub alias: Option<String>,
    pub resolved: Option<String>,
}

impl From<BarLabel> for Context {
    fn from(label: BarLabel) -> Self {
        Self {
            name: label.name,
            thread: label.thread,
            alias: label.alias,
            resolved: label.resolved,
            mute: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Bar {
    pub label: BarLabel,
    unread: usize,
    stage: usize,
    napping: bool,
    workers: Vec<WorkerState>,
    watches: Vec<WatchState>,
    schedule: Vec<ScheduleState>,
    process: Option<Process>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mute: Option<Mute>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair: Option<PairFacts>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Process {
    turn: u64,
    max_turns: u64,
    #[serde(with = "CtxDef")]
    ctx: Ctx,
    #[serde(with = "CacheDef")]
    cache: Cache,
    reset: Option<ResetReason>,
    shift: Option<usize>,
    cost: Option<(f64, Option<f64>, bool)>,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Ctx")]
enum CtxDef {
    Hidden,
    Unknown,
    Percent(u64),
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Cache")]
enum CacheDef {
    Hidden,
    Cold,
    Left { minutes: u64, write_heavy: bool },
}

impl From<&Status> for Bar {
    fn from(status: &Status) -> Self {
        Self {
            label: BarLabel::default(),
            unread: status.unread,
            stage: status.stage,
            napping: status.napping,
            workers: status.workers.clone(),
            watches: status.watches.clone(),
            schedule: status.schedule.clone(),
            process: status.process.as_ref().map(|cell| Process {
                turn: cell.turn,
                max_turns: cell.max_turns,
                ctx: cell.ctx,
                cache: cell.cache,
                reset: cell.reset,
                shift: cell.shift,
                cost: cell.cost.map(|cost| (cost.total, cost.delta, cost.missing)),
            }),
            mute: None,
            pair: None,
        }
    }
}

impl From<Bar> for Status {
    fn from(bar: Bar) -> Self {
        Self {
            unread: bar.unread,
            stage: bar.stage,
            napping: bar.napping,
            workers: bar.workers,
            watches: bar.watches,
            schedule: bar.schedule,
            process: bar.process.map(|cell| ProcessCell {
                turn: cell.turn,
                max_turns: cell.max_turns,
                ctx: cell.ctx,
                cache: cell.cache,
                reset: cell.reset,
                shift: cell.shift,
                cost: cell.cost.map(|(total, delta, missing)| SessionCost {
                    total,
                    delta,
                    missing,
                }),
            }),
            ..Self::default()
        }
    }
}
