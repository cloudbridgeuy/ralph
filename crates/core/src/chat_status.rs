use crate::chat_answer::{parse_answer_args, AnswerArgs};
use crate::chat_cell::{bang, Bang};
use crate::chat_direct::{parse_direct, Direct, DirectLine};
use crate::chat_edit_mode::PromptMode;
use crate::chat_help::{Command, Topic};
use crate::chat_hold::HoldFilter;
use crate::chat_memory::{history_tool, HistoryTool, Label, MemoryCall};
use crate::chat_mute::{parse_mute_args, parse_unmute_args, MuteCommand, UNMUTE};
use crate::chat_nudge::{parse_nudge_args, NudgeCommand};
use crate::chat_open::{parse_open, OpenSyntax};
use crate::chat_process::ProcessCell;
use crate::chat_rerender::parse_rerender_args;
use crate::chat_send_it::{parse_send_it_args, SendItCommand};
use crate::chat_spec::Keyword;
use crate::chat_stage::{parse_stage_args, StageCommand};
use crate::chat_switch::SwitchRequest;
use crate::chat_thread::AutoMode;
use crate::chat_thread_auto::{close_footer, PendingClose};
use crate::chat_thread_cmd::{parse_thread_args, ThreadLine, ThreadOp};
use crate::chat_typo::{escaped, Typo};
use crate::chat_view::{ViewRequest, ViewUsage};
use crate::diff_command::{parse_diff_args, DiffArgs};
use crate::inbox::{Pick, Position, Selection};
use crate::schedule::{Task, TaskStatus};
use crate::schedule_command::{parse_schedule_args, ScheduleCommand};
use crate::status_queue::QueueCell;
use crate::watch_command::{format_left, parse_watch_args, time_left, WatchCommand};
use crate::watch_store::SavedWatch;
use crate::worker::{Attention, ChildState, HarnessId, Report, ReportKind, SessionId, WorkerId};
use crate::worker_costs::args::{parse_costs_args, CostsArgs};
use crate::workers_view::RowState;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub const INBOX_USAGE: &str =
    "Usage: /inbox [next | N | list [--all] | peek N | peek --all <id> | drop N | drop --all]";
const SEPARATOR: &str = " · ";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerState {
    pub id: String,
    pub state: RowState,
}

impl WorkerState {
    pub fn is_gone(&self) -> bool {
        self.state == RowState::Gone
    }

    pub fn is_blocked(&self) -> bool {
        self.state == RowState::Live(WorkerActivity::Permission)
    }

    pub fn is_running(&self) -> bool {
        match self.state {
            RowState::Live(
                WorkerActivity::Running | WorkerActivity::Busy | WorkerActivity::Permission,
            ) => true,
            RowState::Live(WorkerActivity::Reported(_) | WorkerActivity::Idle) | RowState::Gone => {
                false
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkerActivity {
    Reported(ReportKind),
    Permission,
    Busy,
    Idle,
    Running,
}

impl WorkerActivity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reported(kind) => kind.as_str(),
            Self::Permission => "permission",
            Self::Busy => "busy",
            Self::Idle => "idle",
            Self::Running => "running",
        }
    }

    pub fn attention(self) -> Attention {
        match self {
            Self::Reported(kind) => kind.attention(),
            Self::Permission => Attention::NeedsUser,
            Self::Busy | Self::Idle | Self::Running => Attention::Informs,
        }
    }
}

pub fn present_ids(workers: &[WorkerState]) -> Vec<String> {
    workers
        .iter()
        .filter(|worker| !worker.is_gone())
        .map(|worker| worker.id.clone())
        .collect()
}

pub fn actionable_ids(workers: &[WorkerState]) -> Vec<String> {
    present_ids(workers)
        .into_iter()
        .filter(|id| WorkerId::parse(id).is_ok())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchState {
    pub id: String,
    pub left: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleState {
    pub id: String,
    pub time: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunningWorker {
    pub id: WorkerId,
    #[serde(default)]
    pub kind: HarnessId,
    #[serde(default)]
    pub child: ChildState,
}

impl RunningWorker {
    pub fn headless(id: WorkerId, kind: HarnessId) -> Self {
        Self {
            id,
            kind,
            child: ChildState::default(),
        }
    }

    pub fn is_live(&self) -> bool {
        self.child != ChildState::Exited
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawId(String);

impl RawId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listed {
    Worker(RunningWorker),
    Unparsed { raw: RawId, harness: HarnessId },
}

impl Listed {
    pub fn headless(raw: &str, harness: HarnessId) -> Self {
        match WorkerId::parse(raw) {
            Ok(id) => Self::Worker(RunningWorker::headless(id, harness)),
            Err(_) => Self::Unparsed {
                raw: RawId(raw.to_string()),
                harness,
            },
        }
    }

    pub fn id(&self) -> &str {
        match self {
            Self::Worker(worker) => worker.id.as_str(),
            Self::Unparsed { raw, .. } => &raw.0,
        }
    }

    pub fn harness(&self) -> HarnessId {
        match self {
            Self::Worker(worker) => worker.kind,
            Self::Unparsed { harness, .. } => *harness,
        }
    }

    pub fn worker(&self) -> Option<&RunningWorker> {
        match self {
            Self::Worker(worker) => Some(worker),
            Self::Unparsed { .. } => None,
        }
    }

    pub fn worker_mut(&mut self) -> Option<&mut RunningWorker> {
        match self {
            Self::Worker(worker) => Some(worker),
            Self::Unparsed { .. } => None,
        }
    }

    pub fn is_live(&self) -> bool {
        self.worker().is_none_or(RunningWorker::is_live)
    }
}

pub fn parsed_workers(listed: Vec<Listed>) -> Vec<RunningWorker> {
    listed
        .into_iter()
        .filter_map(|entry| match entry {
            Listed::Worker(worker) => Some(worker),
            Listed::Unparsed { .. } => None,
        })
        .collect()
}

pub fn live_workers(workers: &[RunningWorker]) -> impl Iterator<Item = &RunningWorker> {
    workers.iter().filter(|worker| worker.is_live())
}

pub fn live_ids(listed: &[Listed]) -> Vec<WorkerId> {
    listed
        .iter()
        .filter_map(Listed::worker)
        .filter(|worker| worker.is_live())
        .map(|worker| worker.id.clone())
        .collect()
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    pub unread: usize,
    pub closes: Vec<PendingClose>,
    pub workers: Vec<WorkerState>,
    pub watches: Vec<WatchState>,
    pub schedule: Vec<ScheduleState>,
    pub process: Option<ProcessCell>,
    pub napping: bool,
    pub queue: Option<QueueCell>,
    pub hold: Option<HoldFilter>,
    pub stage: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WebAccess {
    pub tailscale: bool,
    pub lan: Option<std::net::Ipv4Addr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebCommand {
    Show(WebAccess),
    ListLan,
    Stop,
    Usage,
}

impl WebCommand {
    pub fn parse(args: &str) -> Self {
        let words: Vec<_> = args.split_whitespace().collect();
        match words.as_slice() {
            [] => Self::Show(WebAccess::default()),
            ["--lan"] => Self::ListLan,
            ["stop"] => Self::Stop,
            ["--tailscale"] => Self::Show(WebAccess {
                tailscale: true,
                lan: None,
            }),
            ["--lan", ip] | ["--lan", ip, "--tailscale"] | ["--tailscale", "--lan", ip] => {
                ip.parse().map_or(Self::Usage, |ip| {
                    Self::Show(WebAccess {
                        tailscale: words.len() == 3,
                        lan: Some(ip),
                    })
                })
            }
            _ => Self::Usage,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listing {
    Unread,
    Recent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Send(String),
    Mistyped(Typo),
    Shell(String),
    ReadInbox(Selection),
    ListInbox(Listing),
    PeekInbox(Pick),
    DropInbox(Position),
    DropAllInbox,
    InboxUsage,
    Watch(WatchCommand),
    Schedule(ScheduleCommand),
    Diff(DiffArgs),
    Tour(Option<WorkerId>),
    Workers(Option<String>),
    WorkerCosts(CostsArgs),
    Hold(HoldFilter),
    Nudge(NudgeCommand),
    Direct(Direct),
    SendIt(SendItCommand),
    Stage(StageCommand),
    Switch {
        parsed: Result<SwitchRequest, String>,
        line: String,
    },
    Surf {
        line: String,
    },
    ThreadOp {
        op: Result<ThreadOp, String>,
        line: String,
    },
    CloseThread {
        parsed: Result<Option<AutoMode>, String>,
        line: String,
    },
    Open(Result<WorkerId, OpenSyntax>),
    Answer(Result<AnswerArgs, String>),
    History(MemoryCall),
    HistoryRefused {
        tool: HistoryTool,
        message: String,
    },
    View(Result<ViewRequest, ViewUsage>),
    Rerender(Result<usize, String>),
    Help(Option<Topic>),
    Config,
    Info,
    Web(WebCommand),
    Mute(MuteCommand),
    Ignore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxSub {
    Next,
    List,
    Peek,
    Drop,
}

impl Keyword for InboxSub {
    const ALL: &'static [Self] = &[
        InboxSub::Next,
        InboxSub::List,
        InboxSub::Peek,
        InboxSub::Drop,
    ];

    fn word(self) -> &'static str {
        match self {
            InboxSub::Next => "next",
            InboxSub::List => "list",
            InboxSub::Peek => "peek",
            InboxSub::Drop => "drop",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryFlag {
    Cursor,
}

impl Keyword for HistoryFlag {
    const ALL: &'static [Self] = &[HistoryFlag::Cursor];

    fn word(self) -> &'static str {
        match self {
            HistoryFlag::Cursor => "--cursor",
        }
    }
}

fn history_route(tool: HistoryTool, words: &str, cursor: Option<&str>) -> Route {
    match history_tool(tool.name(), words, cursor, None) {
        Ok(call) => Route::History(call),
        Err(message) => Route::HistoryRefused { tool, message },
    }
}

fn rules_route(args: &str) -> Route {
    let (words, cursor) = split_cursor(args);
    if !words.trim().is_empty() {
        return Route::HistoryRefused {
            tool: HistoryTool::Search,
            message: "Usage: /rules [--cursor <c>]".to_string(),
        };
    }
    match history_tool(
        HistoryTool::Search.name(),
        "",
        cursor,
        Some(Label::Rule.as_str()),
    ) {
        Ok(call) => Route::History(call),
        Err(message) => Route::HistoryRefused {
            tool: HistoryTool::Search,
            message,
        },
    }
}

impl Route {
    pub fn allowing(self, skills: &[String]) -> Self {
        match self {
            Route::Mistyped(typo) if typo.names_skill(skills) => Route::Send(typo.into_line()),
            route => route,
        }
    }

    pub fn runs_mid_turn(&self) -> bool {
        match self {
            Route::Workers(_)
            | Route::WorkerCosts(_)
            | Route::PeekInbox(_)
            | Route::ListInbox(_)
            | Route::Help(_)
            | Route::Mistyped(_)
            | Route::Config
            | Route::Info
            | Route::Mute(_)
            | Route::Stage(StageCommand::Show | StageCommand::Raw | StageCommand::Usage)
            | Route::Answer(_)
            | Route::History(_)
            | Route::HistoryRefused { .. }
            | Route::InboxUsage
            | Route::Watch(WatchCommand::List | WatchCommand::Usage)
            | Route::Schedule(ScheduleCommand::List | ScheduleCommand::Usage)
            | Route::Tour(None)
            | Route::Diff(DiffArgs::Usage(_) | DiffArgs::UnclosedQuote)
            | Route::Switch { parsed: Err(_), .. }
            | Route::ThreadOp { op: Err(_), .. }
            | Route::CloseThread { parsed: Err(_), .. } => true,
            Route::ThreadOp { op: Ok(op), .. } => !matches!(op, ThreadOp::Merge { .. }),
            Route::Open(_)
            | Route::Web(_)
            | Route::Send(_)
            | Route::Shell(_)
            | Route::ReadInbox(_)
            | Route::DropInbox(_)
            | Route::DropAllInbox
            | Route::Hold(_)
            | Route::Nudge(_)
            | Route::Direct(_)
            | Route::SendIt(_)
            | Route::Stage(_)
            | Route::Switch { parsed: Ok(_), .. }
            | Route::Surf { .. }
            | Route::CloseThread { parsed: Ok(_), .. }
            | Route::View(_)
            | Route::Rerender(_)
            | Route::Watch(WatchCommand::Start(_) | WatchCommand::Stop(_))
            | Route::Schedule(ScheduleCommand::Cancel(_))
            | Route::Tour(Some(_))
            | Route::Diff(DiffArgs::Target(_))
            | Route::Ignore => false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum EmptySubmit {
    #[default]
    Inbox,
    InboxFirst(String),
    Phrase(String),
}

pub fn empty_route(unread: usize, empty: &EmptySubmit) -> Route {
    match empty {
        EmptySubmit::Phrase(phrase) => Route::Send(phrase.clone()),
        _ if unread > 0 => Route::ReadInbox(Selection::All),
        EmptySubmit::InboxFirst(phrase) => Route::Send(phrase.clone()),
        EmptySubmit::Inbox => Route::Ignore,
    }
}

pub fn route_input(
    line: &str,
    unread: usize,
    empty: &EmptySubmit,
    hold_targets: &BTreeSet<String>,
) -> Route {
    let line = line.trim();
    for command in Command::ALL {
        if let Some(args) = command.args(line) {
            return match command {
                Command::Help => help_route(args, line),
                Command::Web => Route::Web(WebCommand::parse(args)),
                Command::Inbox => inbox_route(args),
                Command::Watch => Route::Watch(parse_watch_args(args)),
                Command::Schedule => Route::Schedule(parse_schedule_args(args)),
                Command::Diff => Route::Diff(parse_diff_args(args)),
                Command::Tour => Route::Tour(
                    match args.split_whitespace().collect::<Vec<_>>().as_slice() {
                        ["worker", id] => WorkerId::parse(id).ok(),
                        _ => None,
                    },
                ),
                Command::Workers => workers_route(args, line),
                Command::Hold => hold_route(args, line, hold_targets),
                Command::Nudge => Route::Nudge(parse_nudge_args(args)),
                Command::SendIt => Route::SendIt(parse_send_it_args(args)),
                Command::Stage => Route::Stage(parse_stage_args(args)),
                Command::Thread => match parse_thread_args(args) {
                    ThreadLine::Switch(parsed) => Route::Switch {
                        parsed,
                        line: line.to_string(),
                    },
                    ThreadLine::Surf => Route::Surf {
                        line: line.to_string(),
                    },
                    ThreadLine::Op(op) => Route::ThreadOp {
                        op,
                        line: line.to_string(),
                    },
                    ThreadLine::Close(parsed) => Route::CloseThread {
                        parsed,
                        line: line.to_string(),
                    },
                },
                Command::Open => Route::Open(parse_open(args)),
                Command::Answer => Route::Answer(parse_answer_args(args)),
                Command::Config => Route::Config,
                Command::View => Route::View(ViewRequest::parse(args)),
                Command::Rerender => Route::Rerender(parse_rerender_args(args)),
                Command::Read => {
                    let (words, cursor) = split_cursor(args);
                    history_route(HistoryTool::Read, words, cursor)
                }
                Command::Search => {
                    let (words, cursor) = split_cursor(args);
                    history_route(HistoryTool::Search, words, cursor)
                }
                Command::Rules => rules_route(args),
                Command::Zoom => history_route(HistoryTool::Zoom, args, None),
                Command::Recall => history_route(HistoryTool::Recall, args, None),
                Command::Mute => Route::Mute(parse_mute_args(args)),
                Command::Info => Route::Info,
            };
        }
    }
    if let Some(args) = line
        .strip_prefix(UNMUTE)
        .filter(|args| args.is_empty() || args.starts_with(char::is_whitespace))
    {
        return Route::Mute(parse_unmute_args(args));
    }
    match (line, parse_direct(line)) {
        (_, Some(DirectLine::Message(direct))) => Route::Direct(direct),
        (_, Some(DirectLine::Escaped(rest))) => Route::Send(rest),
        ("", _) => empty_route(unread, empty),
        (message, _) if matches!(bang(message), Bang::Local(_)) => {
            Route::Shell(message.to_string())
        }
        (message, _) => match escaped(message) {
            Some(rest) => Route::Send(rest.to_string()),
            None => Typo::command(message)
                .map_or_else(|| Route::Send(message.to_string()), Route::Mistyped),
        },
    }
}

fn help_route(args: &str, line: &str) -> Route {
    match args.trim() {
        "" => Route::Help(None),
        words => Topic::parse(words).map_or_else(
            || Typo::topic(line).map_or_else(|| Route::Send(line.to_string()), Route::Mistyped),
            |topic| Route::Help(Some(topic)),
        ),
    }
}

fn split_cursor(args: &str) -> (&str, Option<&str>) {
    let args = args.trim();
    let Some((head, cursor)) = args.rsplit_once(char::is_whitespace) else {
        return (args, None);
    };
    let head = head.trim_end();
    let flag = head.rsplit(char::is_whitespace).next().unwrap_or_default();
    match HistoryFlag::parse(flag) {
        Some(HistoryFlag::Cursor) => (&head[..head.len() - flag.len()], Some(cursor)),
        None => (args, None),
    }
}

pub(crate) const WORKER_COSTS: &str = "costs";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkersSub {
    Costs,
}

impl Keyword for WorkersSub {
    const ALL: &'static [Self] = &[WorkersSub::Costs];

    fn word(self) -> &'static str {
        match self {
            WorkersSub::Costs => WORKER_COSTS,
        }
    }
}

fn workers_route(args: &str, line: &str) -> Route {
    let words: Vec<&str> = args.split_whitespace().collect();
    let Some((first, rest)) = words.split_first() else {
        return Route::Workers(None);
    };
    match WorkersSub::parse(first) {
        Some(WorkersSub::Costs) => {
            parse_costs_args(rest).map_or_else(|| Route::Send(line.to_string()), Route::WorkerCosts)
        }
        None if rest.is_empty() => Route::Workers(Some(scheduled_worker_id(first))),
        None => Route::Send(line.to_string()),
    }
}

fn scheduled_worker_id(id: &str) -> String {
    match id.strip_prefix(crate::schedule::SCHEDULE_ID_PREFIX) {
        Some(task) if !task.is_empty() => crate::schedule_worker::worker_id(task),
        _ => id.to_string(),
    }
}

fn hold_route(args: &str, line: &str, targets: &BTreeSet<String>) -> Route {
    let mut tokens = args.split_whitespace();
    let several = tokens.clone().nth(1).is_some();
    let listed = !several || tokens.all(|token| targets.contains(token));
    let filter = HoldFilter::parse(args).filter(|_| listed);
    filter.map_or_else(|| Route::Send(line.to_string()), Route::Hold)
}

fn inbox_route(args: &str) -> Route {
    let words: Vec<&str> = args.split_whitespace().collect();
    let Some((first, rest)) = words.split_first() else {
        return Route::ReadInbox(Selection::All);
    };
    match (InboxSub::parse(first), rest) {
        (Some(InboxSub::Next), []) => Route::ReadInbox(Selection::Next),
        (Some(InboxSub::List), []) => Route::ListInbox(Listing::Unread),
        (Some(InboxSub::List), ["--all"]) => Route::ListInbox(Listing::Recent),
        (Some(InboxSub::Peek), ["--all", id]) => id
            .parse()
            .map_or(Route::InboxUsage, |id| Route::PeekInbox(Pick::Id(id))),
        (Some(InboxSub::Peek), [n]) => n
            .parse()
            .map_or(Route::InboxUsage, |p| Route::PeekInbox(Pick::At(p))),
        (Some(InboxSub::Drop), ["--all"]) => Route::DropAllInbox,
        (Some(InboxSub::Drop), [n]) => n.parse().map_or(Route::InboxUsage, Route::DropInbox),
        (Some(InboxSub::Next | InboxSub::List | InboxSub::Peek | InboxSub::Drop), _) => {
            Route::InboxUsage
        }
        (None, []) => first.parse().map_or(Route::InboxUsage, |p| {
            Route::ReadInbox(Selection::One(Pick::At(p)))
        }),
        (None, _) => Route::InboxUsage,
    }
}

pub fn watch_states(saved: &[SavedWatch], now: chrono::DateTime<chrono::Utc>) -> Vec<WatchState> {
    saved
        .iter()
        .map(|watch| WatchState {
            id: watch.id.clone(),
            left: time_left(watch, now).map(format_left),
        })
        .collect()
}

pub fn schedule_states(
    tasks: &[Task],
    now: chrono::DateTime<chrono::Utc>,
    offset: chrono::FixedOffset,
) -> Vec<ScheduleState> {
    let today = now.with_timezone(&offset).date_naive();
    let mut armed: Vec<&Task> = tasks
        .iter()
        .filter(|task| task.status != TaskStatus::Proposed)
        .collect();
    armed.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
    armed
        .into_iter()
        .map(|task| ScheduleState {
            id: task.id.clone(),
            time: schedule_time(task, today, offset),
        })
        .collect()
}

fn schedule_time(task: &Task, today: chrono::NaiveDate, offset: chrono::FixedOffset) -> String {
    let local = task.at.with_timezone(&offset);
    let time = local.format("%H:%M");
    match (local.date_naive() - today).num_days() {
        days if days > 0 => format!("{time}+{days}d"),
        _ => time.to_string(),
    }
}

pub fn orphan_hint(
    ready_ids: &[String],
    running: &[Listed],
    acp_alive: &[String],
    resumable: &[String],
) -> Option<String> {
    let mut orphans: Vec<&str> = ready_ids
        .iter()
        .filter(|id| !ready_is_covered(id, running, acp_alive, resumable))
        .map(String::as_str)
        .collect();
    orphans.sort_unstable();
    (!orphans.is_empty()).then(|| {
        format!(
            "Leftover workers that are not running: {}. Ask the chat to close_worker them; nothing was removed.",
            orphans.join(", ")
        )
    })
}

fn ready_is_covered(
    id: &str,
    running: &[Listed],
    acp_alive: &[String],
    resumable: &[String],
) -> bool {
    running
        .iter()
        .any(|entry| entry.is_live() && entry.id() == id)
        || acp_alive.iter().any(|alive| alive == id)
        || resumable.iter().any(|session| session == id)
}

pub fn latest_states(reports: &[Report]) -> HashMap<WorkerId, ReportKind> {
    reports
        .iter()
        .flat_map(|r| r.from.workers().iter().map(|id| (id.clone(), r.status)))
        .collect()
}

pub fn shown_state(worker: &RunningWorker, states: &[WorkerState]) -> Option<RowState> {
    if !worker.is_live() {
        return Some(RowState::Gone);
    }
    reported_state(worker.id.as_str(), states)
}

pub fn reported_state(id: &str, states: &[WorkerState]) -> Option<RowState> {
    states
        .iter()
        .find(|state| state.id == id)
        .map(|state| state.state)
}

pub fn worker_states(
    listed: &[Listed],
    seen: &HashMap<WorkerId, ReportKind>,
    sent: &HashSet<String>,
    active: Option<&HashSet<SessionId>>,
    blocked: &HashSet<String>,
) -> Vec<WorkerState> {
    listed
        .iter()
        .map(|entry| {
            let id = entry.id();
            let state = match entry.worker() {
                Some(worker) => {
                    let reported = seen
                        .get(id)
                        .copied()
                        .filter(|status| !superseded(*status, sent.contains(id)));
                    worker_state(worker, blocked.contains(id), reported, active)
                }
                None => RowState::Live(WorkerActivity::Running),
            };
            WorkerState {
                id: id.to_string(),
                state,
            }
        })
        .collect()
}

fn superseded(status: ReportKind, sent: bool) -> bool {
    sent && status.worker_status().is_some()
}

fn worker_state(
    worker: &RunningWorker,
    permission_pending: bool,
    reported: Option<ReportKind>,
    active: Option<&HashSet<SessionId>>,
) -> RowState {
    if !worker.is_live() {
        return RowState::Gone;
    }
    let session_active = active
        .filter(|_| worker.kind == HarnessId::Opencode)
        .map(|active| active.iter().any(|id| id.belongs_to(&worker.id)));
    let activity = match (session_active, reported) {
        _ if permission_pending => WorkerActivity::Permission,
        (Some(true), _) => WorkerActivity::Busy,
        (_, Some(kind)) => WorkerActivity::Reported(kind),
        (Some(false), None) => WorkerActivity::Idle,
        (None, None) => WorkerActivity::Running,
    };
    RowState::Live(activity)
}

fn fit(candidates: Vec<String>, width: usize) -> String {
    let chosen = candidates
        .iter()
        .find(|line| line.width() <= width)
        .or(candidates.last());
    chosen
        .map(|line| truncate_to_width(line, width))
        .unwrap_or_default()
}

pub(crate) fn truncate_to_width(line: &str, width: usize) -> String {
    let mut used = 0;
    line.chars()
        .take_while(|c| {
            used += c.width().unwrap_or(0);
            used <= width
        })
        .collect()
}

pub fn mode_label(mode: PromptMode) -> &'static str {
    match mode {
        PromptMode::Emacs => "",
        PromptMode::ViInsert => "INSERT",
        PromptMode::ViNormal => "NORMAL",
    }
}

pub fn priority_footer(text: &str, width: usize, mode: PromptMode) -> String {
    let label = mode_label(mode);
    let combined = format!("{label}{SEPARATOR}{text}");
    if !label.is_empty() && combined.width() <= width {
        combined
    } else {
        truncate_to_width(text, width)
    }
}

pub fn footer(unread: usize, width: usize, mode: PromptMode) -> String {
    let base = |inbox: Option<String>, full: bool| {
        let mut items = vec!["Enter send".to_string()];
        if full {
            items.push("Ctrl+J newline".to_string());
        }
        items.extend(inbox);
        if full {
            items.push("Ctrl+G editor".to_string());
        }
        items.push("Ctrl+D quit".to_string());
        items.join(SEPARATOR)
    };
    let reports = if unread == 1 { "report" } else { "reports" };
    let hint = |text: String| (unread > 0).then_some(text);
    let inbox = Command::Inbox.name();
    let candidates = vec![
        base(
            hint(format!(
                "{inbox} or Enter on empty prompt reads {unread} {reports}"
            )),
            true,
        ),
        base(hint(format!("{inbox} read {unread} {reports}")), true),
        base(hint(format!("{inbox} {unread}")), false),
        "Enter send".to_string(),
    ];
    let label = mode_label(mode);
    let candidates = if label.is_empty() {
        candidates
    } else {
        candidates
            .into_iter()
            .map(|line| format!("{label}{SEPARATOR}{line}"))
            .chain(std::iter::once(label.to_string()))
            .collect()
    };
    format!("{}\n", fit(candidates, width))
}

pub fn prompt_footer(
    notice: Option<&str>,
    status: &Status,
    width: usize,
    mode: PromptMode,
) -> String {
    if let Some(notice) = notice {
        return priority_footer(notice, width, mode);
    }
    if let Some(closed) = close_footer(&status.closes, width) {
        return priority_footer(&closed, width, mode);
    }
    footer(status.unread, width, mode)
        .trim_end_matches('\n')
        .to_string()
}

#[cfg(test)]
mod orphan_tests;
#[cfg(test)]
mod rerender_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod thread_route_tests;
#[cfg(test)]
mod worker_state_tests;
