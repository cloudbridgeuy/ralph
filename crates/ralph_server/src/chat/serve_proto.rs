use crate::chat::send_it::Screen;
use ralph_core::chat_answer::{AnswerTarget, CHAT_TARGET};
use ralph_core::chat_hold_progress::HoldProgress;
use ralph_core::chat_mute::Mute;
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_recap::RecapData;
use ralph_core::chat_rerender::Reprint;
use ralph_core::chat_send_it::SendItCommand;
use ralph_core::chat_socket::{decode_line, encode_line, MAX_FRAME_BYTES};
use ralph_core::chat_status::Status;
use ralph_core::chat_switch::SwitchRequest;
use ralph_core::chat_thread::{AutoMode, ThreadId, ThreadLabel, ThreadRef};
use ralph_core::chat_thread_cmd::{OpenOpts, ThreadOp};
use ralph_core::chat_thread_id::ThreadRow;
use ralph_core::chat_view::ViewPath;
use ralph_core::diff_command::DiffTarget;
use ralph_core::program_status::{report_for, Phase, Report};
use ralph_core::serve_close::{CloseId, Consent};
pub use ralph_core::serve_event_log::{
    EventSeq, LivenessConfig, PingToken, ReplayOutcome, ServeId,
};
use ralph_core::serve_remote::{version_mismatch_server, BlobChunk, FrameError, RemotePath};
use ralph_core::stream::blocks::{FindToolsFound, OutputBlock, SubagentResult, ToolResultVariant};
use ralph_core::turn_event::TurnEvent;
use ralph_core::worker::{BlockedContent, Report as InboxReport, WorkerId};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::path::PathBuf;

mod bar;
mod remote;
mod stage;

pub use bar::{Bar, BarLabel};
pub use remote::{AttachmentMsg, EditOutcome, HistoryOp, MuteOp, SessionMeta};
pub use stage::{StageForm, StageReply};

pub const VERSION: u32 = 14;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope<B> {
    pub v: u32,
    pub id: u64,
    pub body: B,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ThreadCmd {
    Pull {
        name: ThreadRef,
    },
    Park {
        name: ThreadRef,
    },
    Revive {
        name: ThreadRef,
    },
    Drop {
        name: ThreadRef,
        consent: Consent,
    },
    Merge {
        name: ThreadRef,
        view: bool,
        consent: Consent,
    },
    Open {
        name: ThreadRef,
        #[serde(default)]
        new: bool,
        model: Option<String>,
        auto: Option<AutoMode>,
    },
    Switch {
        name: ThreadRef,
    },
    Main,
    Close {
        name: ThreadRef,
        auto: Option<AutoMode>,
    },
    Settle {
        name: ThreadRef,
        id: CloseId,
        consent: Consent,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadRequest {
    Op(ThreadOp, Consent),
    Attach(SwitchRequest),
    Close(ThreadRef, Option<AutoMode>),
    Settle(ThreadRef, CloseId, Consent),
}

impl ThreadCmd {
    pub fn into_request(self) -> ThreadRequest {
        match self {
            ThreadCmd::Pull { name } => ThreadRequest::Op(ThreadOp::Pull(name), Consent::No),
            ThreadCmd::Park { name } => ThreadRequest::Op(ThreadOp::Park(name), Consent::No),
            ThreadCmd::Revive { name } => ThreadRequest::Op(ThreadOp::Revive(name), Consent::No),
            ThreadCmd::Drop { name, consent } => ThreadRequest::Op(ThreadOp::Drop(name), consent),
            ThreadCmd::Merge {
                name,
                view,
                consent,
            } => ThreadRequest::Op(ThreadOp::Merge { name, view }, consent),
            ThreadCmd::Open {
                name,
                new,
                model,
                auto,
            } => ThreadRequest::Op(
                ThreadOp::Open(OpenOpts {
                    name,
                    new,
                    auto,
                    model,
                }),
                Consent::No,
            ),
            ThreadCmd::Switch { name } => ThreadRequest::Attach(SwitchRequest::Thread(name)),
            ThreadCmd::Main => ThreadRequest::Attach(SwitchRequest::Main),
            ThreadCmd::Close { name, auto } => ThreadRequest::Close(name, auto),
            ThreadCmd::Settle { name, id, consent } => ThreadRequest::Settle(name, id, consent),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMsg {
    Hello {
        proto: u32,
    },
    Send {
        thread: Option<ThreadRef>,
        text: String,
    },
    Cancel {
        thread: Option<ThreadRef>,
    },
    Status {
        thread: Option<ThreadRef>,
    },
    Bar {
        thread: Option<ThreadRef>,
    },
    Thread(ThreadCmd),
    Answer {
        thread: Option<ThreadRef>,
        worker: String,
        request: String,
        option: String,
    },
    Shutdown,
    Reply {
        answer: AskReply,
    },
    SendIt {
        thread: Option<ThreadRef>,
        command: SendItCommand,
        width: usize,
    },
    Stage {
        thread: Option<ThreadRef>,
        form: StageForm,
    },
    Command {
        thread: Option<ThreadRef>,
        line: String,
        width: u16,
        #[serde(default)]
        links: ralph_core::program_status::MarkdownLinks,
    },
    Inbox {
        thread: Option<ThreadRef>,
        line: String,
    },
    Hold {
        thread: Option<ThreadRef>,
        line: String,
        #[serde(default)]
        progress: bool,
    },
    Store {
        thread: Option<ThreadRef>,
    },
    Standing,
    ThreadLive,
    Watch {
        thread: Option<ThreadRef>,
        request: Option<u64>,
    },
    Mute {
        op: MuteOp,
    },
    Recap {
        thread: Option<ThreadRef>,
    },
    Reprint {
        thread: Option<ThreadRef>,
        nth: NonZeroUsize,
    },
    History {
        thread: Option<ThreadRef>,
        op: HistoryOp,
    },
    Threads,
    Diff {
        thread: Option<ThreadRef>,
        target: DiffTarget,
    },
    View {
        thread: Option<ThreadRef>,
        path: ViewPath,
    },
    ReadImage {
        thread: Option<ThreadRef>,
        path: RemotePath,
    },
    Attachment(AttachmentMsg),
    Ping {
        token: PingToken,
    },
    Replay {
        serve_id: ServeId,
        after: EventSeq,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Standing {
    pub covered: Vec<Covered>,
    pub blocked: Vec<StandingBlock>,
    pub asks: Vec<StandingAsk>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Covered {
    pub thread: Option<ThreadId>,
    pub label: Option<ThreadLabel>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandingBlock {
    pub thread: Option<ThreadId>,
    pub worker: WorkerId,
    pub content: BlockedContent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandingAsk {
    pub thread: Option<ThreadId>,
    pub content: BlockedContent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AskKind {
    Line { prompt: String },
    Edit { name: String, content: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskReply {
    Line(Option<String>),
    Edited(EditOutcome),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireReport {
    pub worker: String,
    pub at: String,
    pub status: String,
    pub text: String,
}

impl From<InboxReport> for WireReport {
    fn from(report: InboxReport) -> Self {
        Self {
            worker: report.from.to_string(),
            at: report
                .at
                .to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true),
            status: report.status.as_str().to_string(),
            text: report.text,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireScreen {
    pub text: String,
    pub styled: String,
}

impl From<Screen> for WireScreen {
    fn from(screen: Screen) -> Self {
        Self {
            text: screen.text,
            styled: screen.styled,
        }
    }
}

impl WireScreen {
    pub fn for_terminal(&self, color: bool) -> &str {
        match color {
            true => &self.styled,
            false => &self.text,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PushEvent {
    Inbox {
        thread: Option<ThreadId>,
        report: WireReport,
        unread: usize,
    },
    Alert {
        thread: Option<ThreadLabel>,
        notice: String,
    },
    Blocked {
        thread: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<ThreadLabel>,
        worker: WorkerId,
        content: Option<BlockedContent>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaughtUp {
    Blocked {
        thread: Option<ThreadId>,
        label: Option<ThreadLabel>,
        worker: WorkerId,
        content: Option<BlockedContent>,
    },
    ChatAsk {
        thread: Option<ThreadId>,
        label: Option<ThreadLabel>,
        content: BlockedContent,
    },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMsg {
    Notice {
        text: String,
    },
    Ask {
        ask: AskKind,
    },
    Alert {
        thread: Option<String>,
        notice: String,
    },
    Error {
        message: String,
    },
    Hello {
        proto: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        meta: Option<SessionMeta>,
        serve_id: ServeId,
        head_seq: EventSeq,
    },
    Heartbeat {
        seq: EventSeq,
    },
    Pong {
        token: PingToken,
    },
    Push {
        seq: EventSeq,
        event: PushEvent,
    },
    ReplayEnd {
        head_seq: EventSeq,
        outcome: ReplayOutcome,
    },
    ChatAsk {
        thread: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<ThreadLabel>,
        content: BlockedContent,
    },
    Turn {
        event: TurnEvent,
    },
    TurnDone,
    Screen(WireScreen),
    Prefill {
        line: String,
    },
    Hold {
        line: String,
    },
    HoldProgress {
        workers: Vec<HoldProgress>,
    },
    Unanswered,
    Done {
        message: String,
    },
    Status {
        report: Report,
        unread: usize,
        blocked: Vec<String>,
        turns: u64,
        #[serde(default)]
        stage: usize,
        #[serde(default)]
        bar: Option<Box<Bar>>,
    },
    Blocked {
        thread: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<ThreadLabel>,
        worker: String,
        content: Option<BlockedContent>,
    },
    Inbox {
        thread: Option<ThreadId>,
        report: WireReport,
        unread: usize,
    },
    Report {
        report: WireReport,
    },
    CloseAsk {
        name: ThreadLabel,
        thread: ThreadId,
        auto: AutoMode,
        id: CloseId,
    },
    Stage {
        reply: StageReply,
    },
    Store {
        path: PathBuf,
    },
    Standing(Standing),
    ThreadLive {
        open: Vec<ThreadId>,
        busy: Vec<ThreadId>,
        attached: Vec<ThreadId>,
    },
    Watching {
        sent: String,
    },
    BlobChunk(BlobChunk),
    Mute {
        mute: Option<Mute>,
        #[serde(default)]
        was_muted: bool,
    },
    Recap {
        data: Option<RecapData>,
    },
    Reprint {
        reprint: Reprint,
    },
    History {
        lines: Vec<String>,
    },
    Threads {
        rows: Vec<ThreadRow>,
    },
    DiffDone {
        note: Option<String>,
        empty: bool,
    },
    ViewDone {
        shown: RemotePath,
        base_dir: RemotePath,
    },
    ImageDone {
        shown: RemotePath,
    },
    Attachment {
        path: RemotePath,
    },
}

pub fn push_inbox_event(key: &SessionKey, report: InboxReport, unread: usize) -> PushEvent {
    let report = WireReport::from(report);
    let bytes = report.worker.len() + report.status.len() + report.at.len() + report.text.len();
    let thread = match key {
        SessionKey::Main => None,
        SessionKey::Thread(name) => Some(name.clone()),
    };
    let mut event = PushEvent::Inbox {
        thread,
        report,
        unread,
    };
    let probe = |event: &PushEvent| {
        encode_frame(
            0,
            &ServerMsg::Push {
                seq: EventSeq(u64::MAX),
                event: event.clone(),
            },
        )
        .len()
    };
    if bytes <= MAX_FRAME_BYTES / 8 || (bytes < MAX_FRAME_BYTES && probe(&event) <= MAX_FRAME_BYTES)
    {
        return event;
    }
    if let PushEvent::Inbox { report, .. } = &mut event {
        const MAX_FIELD_BYTES: usize = MAX_FRAME_BYTES / 32;
        for field in [&mut report.worker, &mut report.at, &mut report.text] {
            if field.len() > MAX_FIELD_BYTES {
                field.truncate(field.floor_char_boundary(MAX_FIELD_BYTES - '…'.len_utf8()));
                field.push('…');
            }
        }
    }
    event
}

pub fn inbox_frame(key: &SessionKey, report: InboxReport, unread: usize) -> ServerMsg {
    let report = WireReport::from(report);
    let bytes = report.worker.len() + report.status.len() + report.at.len() + report.text.len();
    let thread = match key {
        SessionKey::Main => None,
        SessionKey::Thread(name) => Some(name.clone()),
    };
    let mut frame = ServerMsg::Inbox {
        thread,
        report,
        unread,
    };
    if bytes <= MAX_FRAME_BYTES / 8
        || (bytes < MAX_FRAME_BYTES && encode_frame(0, &frame).len() <= MAX_FRAME_BYTES)
    {
        return frame;
    }
    if let ServerMsg::Inbox { report, .. } = &mut frame {
        const MAX_FIELD_BYTES: usize = MAX_FRAME_BYTES / 32;
        for field in [&mut report.worker, &mut report.at, &mut report.text] {
            if field.len() > MAX_FIELD_BYTES {
                field.truncate(field.floor_char_boundary(MAX_FIELD_BYTES - '…'.len_utf8()));
                field.push('…');
            }
        }
    }
    frame
}

pub fn turn_frame(event: TurnEvent) -> ServerMsg {
    let mut frame = ServerMsg::Turn { event };
    if encode_frame(0, &frame).len() <= MAX_FRAME_BYTES {
        return frame;
    }
    let mut cap = turn_blocks(&mut frame).map_or(0, |blocks| largest_result_text(blocks));
    while cap > 0 && encode_frame(0, &frame).len() > MAX_FRAME_BYTES {
        cap /= 2;
        if let Some(blocks) = turn_blocks(&mut frame) {
            blocks.iter_mut().for_each(|block| cut_result(block, cap));
        }
    }
    frame
}

fn turn_blocks(frame: &mut ServerMsg) -> Option<&mut Vec<OutputBlock>> {
    match frame {
        ServerMsg::Turn {
            event: TurnEvent::Blocks(blocks),
        } => Some(blocks),
        _ => None,
    }
}

fn largest_result_text(blocks: &mut [OutputBlock]) -> usize {
    blocks
        .iter_mut()
        .filter_map(result_variant)
        .flat_map(|variant| result_text(variant).0)
        .map(|text| text.len())
        .max()
        .unwrap_or(0)
}

fn result_variant(block: &mut OutputBlock) -> Option<&mut ToolResultVariant> {
    match block {
        OutputBlock::ToolResult(result) => Some(&mut result.variant),
        _ => None,
    }
}

fn cut_result(block: &mut OutputBlock, cap: usize) {
    let Some(variant) = result_variant(block) else {
        return;
    };
    let (texts, flag) = result_text(variant);
    let mut cut = false;
    for text in texts {
        if text.len() > cap {
            text.truncate(text.floor_char_boundary(cap.saturating_sub('…'.len_utf8())));
            text.push('…');
            cut = true;
        }
    }
    if let (true, Some(flag)) = (cut, flag) {
        *flag = true;
    }
}

fn result_text(variant: &mut ToolResultVariant) -> (Vec<&mut String>, Option<&mut bool>) {
    match variant {
        ToolResultVariant::ChatTool {
            reply: ralph_core::stream::blocks::ChatReply::Detail { content, .. },
        } => (content.iter_mut().collect(), None),
        ToolResultVariant::ChatTool { .. } => (Vec::new(), None),
        ToolResultVariant::Worker { reply } => (reply.content.iter_mut().collect(), None),
        ToolResultVariant::CallTool(result) => (
            result.content.iter_mut().collect(),
            Some(&mut result.truncated),
        ),
        ToolResultVariant::Bash { content, truncated } => {
            (content.iter_mut().collect(), Some(truncated))
        }
        ToolResultVariant::EditBeforeAfter {
            old_content,
            new_content,
            ..
        } => (vec![old_content, new_content], None),
        ToolResultVariant::EditDiff { diff_content, .. } => (vec![diff_content], None),
        ToolResultVariant::WriteNewFile { content, .. }
        | ToolResultVariant::Grep { content, .. } => (vec![content], None),
        ToolResultVariant::WriteOverwrite {
            before_content,
            after_content,
            ..
        } => (vec![before_content, after_content], None),
        ToolResultVariant::Read {
            content, truncated, ..
        }
        | ToolResultVariant::Glob {
            content, truncated, ..
        } => (vec![content], Some(truncated)),
        ToolResultVariant::TodoWrite { message } => (message.iter_mut().collect(), None),
        ToolResultVariant::NotebookEdit { diff_content, .. } => {
            (diff_content.iter_mut().collect(), None)
        }
        ToolResultVariant::ToolError { content } | ToolResultVariant::Default { content } => {
            (content.iter_mut().collect(), None)
        }
        ToolResultVariant::Script {
            logs,
            result,
            error,
            ..
        } => (
            logs.iter_mut()
                .chain(result.iter_mut())
                .chain(error.iter_mut())
                .collect(),
            None,
        ),
        ToolResultVariant::FindTools(FindToolsFound::Tools { tools, fallback }) => (
            tools
                .iter_mut()
                .map(|tool| &mut tool.summary)
                .chain(fallback.iter_mut())
                .collect(),
            None,
        ),
        ToolResultVariant::FindTools(FindToolsFound::Domains(names)) => {
            (names.iter_mut().collect(), None)
        }
        ToolResultVariant::Subagent { outcome } => match outcome {
            SubagentResult::Completed { summary, .. }
            | SubagentResult::MessageDelivered { summary, .. }
            | SubagentResult::Failed { summary, .. } => (summary.iter_mut().collect(), None),
            SubagentResult::Launched { .. } => (Vec::new(), None),
        },
        ToolResultVariant::EditNoChanges { .. } | ToolResultVariant::WriteNoChanges { .. } => {
            (Vec::new(), None)
        }
    }
}

pub type BlockedKey = (Option<ThreadId>, String);
pub type BlockedMap = BTreeMap<BlockedKey, BlockedContent>;
pub type WorkerBlockedMap = BTreeMap<(Option<ThreadId>, WorkerId), BlockedContent>;
pub type HeardBlockedMap = BTreeMap<(Option<ThreadId>, AnswerTarget), BlockedContent>;

pub fn worker_blocked_pushes(
    prev: &WorkerBlockedMap,
    now: &WorkerBlockedMap,
    label_of: &dyn Fn(&ThreadId) -> ThreadLabel,
) -> Vec<PushEvent> {
    let push = |(thread, worker): &(Option<ThreadId>, WorkerId),
                content: Option<&BlockedContent>| PushEvent::Blocked {
        thread: thread.clone(),
        label: thread.as_ref().map(label_of),
        worker: worker.clone(),
        content: content.cloned(),
    };
    let raised = now
        .iter()
        .filter(|(key, content)| prev.get(*key) != Some(content))
        .map(|(key, content)| push(key, Some(content)));
    let settled = prev
        .keys()
        .filter(|key| !now.contains_key(*key))
        .map(|key| push(key, None));
    raised.chain(settled).collect()
}

pub fn catch_up_v14(heard: &HeardBlockedMap, standing: &Standing) -> Vec<CaughtUp> {
    let label_of = |id: &ThreadId| {
        standing
            .covered
            .iter()
            .find(|session| session.thread.as_ref() == Some(id))
            .and_then(|session| session.label.clone())
            .unwrap_or_else(|| ThreadLabel::of(id))
    };
    let covered = |thread: &Option<ThreadId>| {
        standing
            .covered
            .iter()
            .any(|session| session.thread == *thread)
    };
    let prev: WorkerBlockedMap = heard
        .iter()
        .filter_map(|((thread, target), content)| match target {
            AnswerTarget::Worker(worker) if covered(thread) => {
                Some(((thread.clone(), worker.clone()), content.clone()))
            }
            _ => None,
        })
        .collect();
    let now: WorkerBlockedMap = standing
        .blocked
        .iter()
        .map(|block| {
            (
                (block.thread.clone(), block.worker.clone()),
                block.content.clone(),
            )
        })
        .collect();
    let mut events: Vec<CaughtUp> = worker_blocked_pushes(&prev, &now, &label_of)
        .into_iter()
        .filter_map(|event| match event {
            PushEvent::Blocked {
                thread,
                label,
                worker,
                content,
            } => Some(CaughtUp::Blocked {
                thread,
                label,
                worker,
                content,
            }),
            _ => None,
        })
        .collect();
    let asks = standing
        .asks
        .iter()
        .filter(|ask| heard.get(&(ask.thread.clone(), AnswerTarget::Chat)) != Some(&ask.content))
        .map(|ask| CaughtUp::ChatAsk {
            thread: ask.thread.clone(),
            label: ask.thread.as_ref().map(label_of),
            content: ask.content.clone(),
        });
    events.extend(asks);
    events
}

pub fn blocked_pushes(
    prev: &BlockedMap,
    now: &BlockedMap,
    label_of: &dyn Fn(&ThreadId) -> ThreadLabel,
) -> Vec<ServerMsg> {
    let push =
        |(thread, worker): &BlockedKey, content: Option<&BlockedContent>| ServerMsg::Blocked {
            thread: thread.clone(),
            label: thread.as_ref().map(label_of),
            worker: worker.clone(),
            content: content.cloned(),
        };
    let raised = now
        .iter()
        .filter(|(key, content)| prev.get(*key) != Some(content))
        .map(|(key, content)| push(key, Some(content)));
    let settled = prev
        .keys()
        .filter(|key| !now.contains_key(*key))
        .map(|key| push(key, None));
    raised.chain(settled).collect()
}

pub fn catch_up(heard: &BlockedMap, standing: &Standing) -> Vec<ServerMsg> {
    let label_of = |id: &ThreadId| {
        standing
            .covered
            .iter()
            .find(|session| session.thread.as_ref() == Some(id))
            .and_then(|session| session.label.clone())
            .unwrap_or_else(|| ThreadLabel::of(id))
    };
    let covered = |thread: &Option<ThreadId>| {
        standing
            .covered
            .iter()
            .any(|session| session.thread == *thread)
    };
    let prev: BlockedMap = heard
        .iter()
        .filter(|((thread, worker), _)| worker != CHAT_TARGET && covered(thread))
        .map(|(key, content)| (key.clone(), content.clone()))
        .collect();
    let now: BlockedMap = standing
        .blocked
        .iter()
        .map(|block| {
            let key = (block.thread.clone(), block.worker.to_string());
            (key, block.content.clone())
        })
        .collect();
    let asks = standing
        .asks
        .iter()
        .filter(|ask| {
            heard.get(&(ask.thread.clone(), CHAT_TARGET.to_string())) != Some(&ask.content)
        })
        .map(|ask| ServerMsg::Blocked {
            thread: ask.thread.clone(),
            label: ask.thread.as_ref().map(label_of),
            worker: CHAT_TARGET.to_string(),
            content: Some(ask.content.clone()),
        });
    let mut frames = blocked_pushes(&prev, &now, &label_of);
    frames.extend(asks);
    frames
}

pub fn status_frame(status: &Status, turns: u64, phase: Phase) -> ServerMsg {
    let mut blocked: Vec<String> = status
        .workers
        .iter()
        .filter(|worker| worker.is_blocked())
        .map(|worker| worker.id.clone())
        .collect();
    blocked.sort();
    ServerMsg::Status {
        report: report_for(phase, status),
        unread: status.unread,
        blocked,
        turns,
        stage: status.stage,
        bar: Some(Box::new(Bar::from(status))),
    }
}

pub fn hello_reply(proto: u32) -> ServerMsg {
    hello_reply_with_identity(proto, None, ServeId::default(), EventSeq::ZERO)
}

pub fn hello_reply_with_meta(proto: u32, meta: Option<SessionMeta>) -> ServerMsg {
    hello_reply_with_identity(proto, meta, ServeId::default(), EventSeq::ZERO)
}

pub fn hello_reply_with_identity(
    proto: u32,
    meta: Option<SessionMeta>,
    serve_id: ServeId,
    head_seq: EventSeq,
) -> ServerMsg {
    if proto == VERSION {
        ServerMsg::Hello {
            proto: VERSION,
            meta,
            serve_id,
            head_seq,
        }
    } else {
        ServerMsg::Error {
            message: version_mismatch_server(proto, VERSION),
        }
    }
}

pub fn encode_frame<B: Serialize>(id: u64, body: &B) -> String {
    encode_line(&Envelope {
        v: VERSION,
        id,
        body,
    })
}

pub fn decode_frame<B: DeserializeOwned>(line: &str) -> Result<Envelope<B>, FrameError> {
    if line.len() > MAX_FRAME_BYTES {
        return Err(FrameError::TooLarge {
            bytes: line.len(),
            limit: MAX_FRAME_BYTES,
        });
    }
    let Envelope { v, id, body } =
        decode_line::<Envelope<Value>>(line).map_err(FrameError::Malformed)?;
    if v != VERSION {
        return Err(FrameError::VersionMismatch {
            got: v,
            expected: VERSION,
        });
    }
    let body = serde_json::from_value(body).map_err(|e| FrameError::BadBody(e.to_string()))?;
    Ok(Envelope { v, id, body })
}

#[cfg(test)]
mod subagent_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod thinking_tests;
