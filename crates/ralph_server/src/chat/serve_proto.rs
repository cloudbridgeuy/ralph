use crate::chat::send_it::Screen;
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_send_it::SendItCommand;
use ralph_core::chat_socket::{decode_line, encode_line, MAX_FRAME_BYTES};
use ralph_core::chat_status::Status;
use ralph_core::chat_switch::SwitchRequest;
use ralph_core::chat_thread::{AutoMode, ThreadId, ThreadLabel, ThreadRef};
use ralph_core::chat_thread_cmd::{OpenOpts, ThreadOp};
use ralph_core::program_status::{report_for, Phase, Report};
use ralph_core::serve_close::{CloseId, Consent};
use ralph_core::stream::blocks::{OutputBlock, ToolResultVariant};
use ralph_core::turn_event::TurnEvent;
use ralph_core::worker::{BlockedContent, Report as InboxReport};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;

mod stage;

pub use stage::{StageForm, StageReply};

pub const VERSION: u32 = 4;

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
    },
    Merge {
        name: ThreadRef,
        view: bool,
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
    Op(ThreadOp),
    Attach(SwitchRequest),
    Close(ThreadRef, Option<AutoMode>),
    Settle(ThreadRef, CloseId, Consent),
}

impl ThreadCmd {
    pub fn into_request(self) -> ThreadRequest {
        match self {
            ThreadCmd::Pull { name } => ThreadRequest::Op(ThreadOp::Pull(name)),
            ThreadCmd::Park { name } => ThreadRequest::Op(ThreadOp::Park(name)),
            ThreadCmd::Revive { name } => ThreadRequest::Op(ThreadOp::Revive(name)),
            ThreadCmd::Drop { name } => ThreadRequest::Op(ThreadOp::Drop(name)),
            ThreadCmd::Merge { name, view } => ThreadRequest::Op(ThreadOp::Merge { name, view }),
            ThreadCmd::Open {
                name,
                new,
                model,
                auto,
            } => ThreadRequest::Op(ThreadOp::Open(OpenOpts {
                name,
                new,
                auto,
                model,
            })),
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AskKind {
    Line { prompt: String },
    Edit { path: PathBuf },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskReply {
    Line(Option<String>),
    Edited(Result<(), String>),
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

#[derive(Serialize, Deserialize)]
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
    },
    Turn {
        event: TurnEvent,
    },
    TurnDone,
    Screen(WireScreen),
    Prefill {
        line: String,
    },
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
    },
    Blocked {
        thread: Option<ThreadId>,
        worker: String,
        content: Option<BlockedContent>,
    },
    Inbox {
        thread: Option<ThreadId>,
        report: WireReport,
        unread: usize,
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
        ToolResultVariant::EditNoChanges { .. } | ToolResultVariant::WriteNoChanges { .. } => {
            (Vec::new(), None)
        }
    }
}

pub type BlockedKey = (Option<ThreadId>, String);
pub type BlockedMap = BTreeMap<BlockedKey, BlockedContent>;

pub fn blocked_pushes(prev: &BlockedMap, now: &BlockedMap) -> Vec<ServerMsg> {
    let push =
        |(thread, worker): &BlockedKey, content: Option<&BlockedContent>| ServerMsg::Blocked {
            thread: thread.clone(),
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

pub fn status_frame(status: &Status, turns: u64) -> ServerMsg {
    let mut blocked: Vec<String> = status
        .workers
        .iter()
        .filter(|worker| worker.is_blocked())
        .map(|worker| worker.id.clone())
        .collect();
    blocked.sort();
    ServerMsg::Status {
        report: report_for(Phase::Prompt, status),
        unread: status.unread,
        blocked,
        turns,
        stage: status.stage,
    }
}

pub fn hello_reply(proto: u32) -> ServerMsg {
    if proto == VERSION {
        ServerMsg::Hello { proto: VERSION }
    } else {
        ServerMsg::Error {
            message: format!("Unsupported serve protocol {proto}, expected {VERSION}"),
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

pub fn decode_frame<B: DeserializeOwned>(line: &str) -> Result<Envelope<B>, String> {
    if line.len() > MAX_FRAME_BYTES {
        return Err(format!("Frame exceeds {MAX_FRAME_BYTES} bytes"));
    }
    let Envelope { v, id, body } = decode_line::<Envelope<Value>>(line)?;
    if v != VERSION {
        return Err(format!(
            "Unsupported protocol version {v}, expected {VERSION}"
        ));
    }
    let body = serde_json::from_value(body).map_err(|e| format!("Malformed frame body: {e}"))?;
    Ok(Envelope { v, id, body })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_status::{WorkerActivity, WorkerState};
    use ralph_core::program_status::{Kind, State};
    use ralph_core::turn_event::Wait;
    use ralph_core::worker::ReportKind;
    use ralph_core::workers_view::RowState;

    fn bash_result(content: String) -> OutputBlock {
        OutputBlock::tool_result(
            "Bash",
            false,
            ToolResultVariant::Bash {
                content: Some(content),
                truncated: false,
            },
        )
    }

    fn bash_truncated(frame: &ServerMsg) -> Vec<bool> {
        let ServerMsg::Turn {
            event: TurnEvent::Blocks(blocks),
        } = frame
        else {
            return Vec::new();
        };
        blocks
            .iter()
            .filter_map(|block| match block {
                OutputBlock::ToolResult(result) => match &result.variant {
                    ToolResultVariant::Bash { truncated, .. } => Some(*truncated),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_blocks_event_over_the_limit_is_cut_to_fit_and_flags_each_cut_result() {
        let each = "x".repeat(MAX_FRAME_BYTES * 3 / 5);
        let blocks = vec![bash_result(each.clone()), bash_result(each)];
        let frame = turn_frame(TurnEvent::Blocks(blocks));
        assert!(encode_frame(0, &frame).len() <= MAX_FRAME_BYTES);
        assert_eq!(bash_truncated(&frame), [true, true]);
    }

    #[test]
    fn a_blocks_event_under_the_limit_is_unchanged() {
        let event = TurnEvent::Blocks(vec![bash_result("é".repeat(1000))]);
        let plain = ServerMsg::Turn {
            event: event.clone(),
        };
        assert_eq!(encode_frame(0, &turn_frame(event)), encode_frame(0, &plain));
    }

    fn server_messages() -> Vec<ServerMsg> {
        vec![
            ServerMsg::Error {
                message: "m".into(),
            },
            ServerMsg::Hello { proto: VERSION },
            ServerMsg::Turn {
                event: TurnEvent::Busy(Wait::Tool),
            },
            ServerMsg::Turn {
                event: TurnEvent::Idle,
            },
            ServerMsg::TurnDone,
            ServerMsg::Done {
                message: "ok".into(),
            },
            ServerMsg::Status {
                report: Report {
                    state: State::Blocked(Kind::Question),
                    msg: Some("1 worker report".into()),
                },
                unread: 1,
                blocked: vec!["w1".into()],
                turns: 4,
                stage: 2,
            },
            ServerMsg::Blocked {
                thread: Some(ThreadId::parse("side").unwrap()),
                worker: "w1".into(),
                content: Some(content("r1", "Bash")),
            },
            ServerMsg::Blocked {
                thread: None,
                worker: "w1".into(),
                content: None,
            },
        ]
    }

    fn content(request_id: &str, tool: &str) -> BlockedContent {
        BlockedContent {
            request_id: request_id.into(),
            tool: tool.into(),
            summary: "ls".into(),
            options: Vec::new(),
            pending: Vec::new(),
        }
    }

    fn key(thread: Option<&str>, worker: &str) -> BlockedKey {
        (
            thread.map(|s| ThreadId::parse(s).unwrap()),
            worker.to_string(),
        )
    }

    fn pushes(prev: &BlockedMap, now: &BlockedMap) -> Vec<serde_json::Value> {
        blocked_pushes(prev, now)
            .iter()
            .map(|msg| serde_json::to_value(msg).unwrap())
            .collect()
    }

    fn blocked(thread: Option<&str>, worker: &str, content: Option<BlockedContent>) -> Value {
        serde_json::to_value(ServerMsg::Blocked {
            thread: thread.map(|s| ThreadId::parse(s).unwrap()),
            worker: worker.into(),
            content,
        })
        .unwrap()
    }

    #[test]
    fn blocked_pushes_report_new_changed_and_settled_requests() {
        let first = content("r1", "Bash");
        let second = content("r2", "Bash");
        let none = BlockedMap::new();
        let one = BlockedMap::from([(key(None, "w1"), first.clone())]);
        assert_eq!(
            pushes(&none, &one),
            vec![blocked(None, "w1", Some(first.clone()))]
        );
        assert!(pushes(&one, &one).is_empty());
        let changed = BlockedMap::from([(key(None, "w1"), second.clone())]);
        assert_eq!(
            pushes(&one, &changed),
            vec![blocked(None, "w1", Some(second))]
        );
        let side = BlockedMap::from([(key(Some("side"), "w1"), first)]);
        assert_eq!(
            pushes(&side, &none),
            vec![blocked(Some("side"), "w1", None)]
        );
    }

    fn tref(s: &str) -> ThreadRef {
        ThreadRef::parse(s).unwrap()
    }

    fn client_messages() -> Vec<ClientMsg> {
        vec![
            ClientMsg::Hello { proto: VERSION },
            ClientMsg::Send {
                thread: None,
                text: "hi".into(),
            },
            ClientMsg::Send {
                thread: Some(tref("side")),
                text: "hi".into(),
            },
            ClientMsg::Thread(ThreadCmd::Merge {
                name: tref("side"),
                view: true,
            }),
            ClientMsg::Cancel { thread: None },
            ClientMsg::Cancel {
                thread: Some(tref("side")),
            },
            ClientMsg::Status { thread: None },
            ClientMsg::Shutdown,
        ]
    }

    #[test]
    fn client_messages_round_trip() {
        for msg in client_messages() {
            let decoded = decode_frame::<ClientMsg>(&encode_frame(7, &msg)).unwrap();
            assert_eq!(
                decoded,
                Envelope {
                    v: VERSION,
                    id: 7,
                    body: msg
                }
            );
        }
    }

    #[test]
    fn server_messages_round_trip() {
        for msg in server_messages() {
            let decoded = decode_frame::<ServerMsg>(&encode_frame(9, &msg)).unwrap();
            assert_eq!((decoded.v, decoded.id), (VERSION, 9));
            assert_eq!(
                serde_json::to_value(&decoded.body).unwrap(),
                serde_json::to_value(&msg).unwrap()
            );
        }
    }

    fn worker(id: &str, state: WorkerActivity) -> WorkerState {
        WorkerState {
            id: id.into(),
            state: RowState::Live(state),
        }
    }

    #[test]
    fn status_frame_reports_sorted_blocked_workers_and_unread() {
        let status = Status {
            unread: 2,
            workers: vec![
                worker("b", WorkerActivity::Permission),
                worker("c", WorkerActivity::Running),
                worker("a", WorkerActivity::Permission),
            ],
            ..Status::default()
        };
        let line = encode_frame(5, &status_frame(&status, 3));
        assert_eq!(
            line.trim_end(),
            r#"{"v":4,"id":5,"body":{"type":"status","report":{"state":{"Blocked":"Question"},"msg":"2 worker reports"},"unread":2,"blocked":["a","b"],"turns":3,"stage":0}}"#
        );
    }

    #[test]
    fn the_stage_count_survives_a_status_round_trip() {
        let status = Status {
            stage: 3,
            ..Status::default()
        };
        let line = encode_frame(1, &status_frame(&status, 0));
        let decoded = decode_frame::<ServerMsg>(&line).unwrap();
        assert!(matches!(decoded.body, ServerMsg::Status { stage: 3, .. }));
    }

    #[test]
    fn a_cancel_travels_under_the_cancel_type() {
        let line = encode_frame(
            4,
            &ClientMsg::Cancel {
                thread: Some(tref("side")),
            },
        );
        assert_eq!(
            line.trim_end(),
            r#"{"v":4,"id":4,"body":{"type":"cancel","thread":"side"}}"#
        );
    }

    #[test]
    fn a_question_and_its_reply_survive_the_wire() {
        let ask =
            r#"{"v":4,"id":6,"body":{"type":"ask","ask":{"kind":"line","prompt":"Arm it? "}}}"#;
        let decoded = decode_frame::<ServerMsg>(ask).unwrap();
        let ServerMsg::Ask {
            ask: AskKind::Line { prompt },
        } = decoded.body
        else {
            panic!("not a line question");
        };
        assert_eq!(prompt, "Arm it? ");
        for (reply, json) in [
            (AskReply::Line(Some("y".into())), r#"{"line":"y"}"#),
            (AskReply::Line(None), r#"{"line":null}"#),
        ] {
            let line = encode_frame(
                7,
                &ClientMsg::Reply {
                    answer: reply.clone(),
                },
            );
            assert_eq!(
                line.trim_end(),
                format!(r#"{{"v":4,"id":7,"body":{{"type":"reply","answer":{json}}}}}"#)
            );
            let back = decode_frame::<ClientMsg>(line.trim_end()).unwrap();
            assert_eq!(back.body, ClientMsg::Reply { answer: reply });
        }
        let notice = encode_frame(
            5,
            &ServerMsg::Notice {
                text: "armed".into(),
            },
        );
        assert_eq!(
            notice.trim_end(),
            r#"{"v":4,"id":5,"body":{"type":"notice","text":"armed"}}"#
        );
    }

    #[test]
    fn a_turn_event_travels_under_the_turn_type() {
        let line = encode_frame(
            3,
            &ServerMsg::Turn {
                event: TurnEvent::Busy(Wait::Tool),
            },
        );
        assert_eq!(
            line.trim_end(),
            r#"{"v":4,"id":3,"body":{"type":"turn","event":{"Busy":"Tool"}}}"#
        );
    }

    #[test]
    fn a_close_ask_survives_the_wire() {
        let ask = r#"{"v":4,"id":8,"body":{"type":"close_ask","name":"side","thread":"t1","auto":"merge","id":1}}"#;
        let decoded = decode_frame::<ServerMsg>(ask).unwrap();
        assert_eq!(encode_frame(8, &decoded.body).trim_end(), ask);
        let settle = r#"{"v":4,"id":9,"body":{"type":"thread","op":"settle","name":"side","id":1,"consent":"Yes"}}"#;
        let ClientMsg::Thread(cmd) = decode_frame::<ClientMsg>(settle).unwrap().body else {
            panic!("not a thread frame");
        };
        assert_eq!(
            encode_frame(9, &ClientMsg::Thread(cmd.clone())).trim_end(),
            settle
        );
        let id = serde_json::from_str::<CloseId>("1").unwrap();
        assert_eq!(
            cmd.into_request(),
            ThreadRequest::Settle(tref("side"), id, Consent::Yes)
        );
        let close = ThreadCmd::Close {
            name: tref("side"),
            auto: Some(AutoMode::Drop),
        };
        assert_eq!(
            close.into_request(),
            ThreadRequest::Close(tref("side"), Some(AutoMode::Drop))
        );
    }

    #[test]
    fn a_thread_command_travels_under_the_thread_type() {
        let line = encode_frame(
            2,
            &ClientMsg::Thread(ThreadCmd::Pull { name: tref("auth") }),
        );
        assert_eq!(
            line.trim_end(),
            r#"{"v":4,"id":2,"body":{"type":"thread","op":"pull","name":"auth"}}"#
        );
    }

    #[test]
    fn a_thread_command_parses_names_at_the_boundary() {
        let merge = ThreadCmd::Merge {
            name: tref("auth"),
            view: true,
        };
        assert_eq!(
            merge.into_request(),
            ThreadRequest::Op(ThreadOp::Merge {
                name: tref("auth"),
                view: true
            })
        );
        assert!(serde_json::from_str::<ThreadCmd>(r#"{"op":"drop","name":"bad\u001b"}"#).is_err());
        assert!(serde_json::from_str::<ThreadCmd>(r#"{"op":"pull","name":"main"}"#).is_err());
    }

    #[test]
    fn open_and_switch_parse_to_requests() {
        let line = r#"{"type":"thread","op":"open","name":"auth","auto":"merge"}"#;
        let ClientMsg::Thread(open) = serde_json::from_str(line).unwrap() else {
            panic!("expected a thread command");
        };
        let auth = tref("auth");
        assert_eq!(
            open.into_request(),
            ThreadRequest::Op(ThreadOp::Open(OpenOpts {
                name: auth.clone(),
                new: false,
                auto: Some(AutoMode::Merge),
                model: None
            }))
        );
        assert_eq!(
            ThreadCmd::Switch { name: auth.clone() }.into_request(),
            ThreadRequest::Attach(SwitchRequest::Thread(auth))
        );
        assert_eq!(
            ThreadCmd::Main.into_request(),
            ThreadRequest::Attach(SwitchRequest::Main)
        );
    }

    #[test]
    fn hello_is_answered_with_the_served_version() {
        assert!(matches!(
            hello_reply(VERSION),
            ServerMsg::Hello { proto } if proto == VERSION
        ));
    }

    #[test]
    fn hello_with_another_version_is_an_error_naming_both() {
        let ServerMsg::Error { message } = hello_reply(VERSION + 1) else {
            panic!("not an error");
        };
        assert!(message.contains(&(VERSION + 1).to_string()), "{message}");
        assert!(message.contains("expected"), "{message}");
    }

    #[test]
    fn another_version_is_refused_even_with_an_unknown_body() {
        let line = r#"{"v":5,"id":1,"body":{"type":"from_the_future"}}"#;
        let error = decode_frame::<ClientMsg>(line).unwrap_err();
        assert!(error.contains('4'), "{error}");
    }

    #[test]
    fn a_frame_over_the_cap_is_refused() {
        let message = "a".repeat(MAX_FRAME_BYTES);
        let line = encode_frame(1, &ServerMsg::Error { message });
        assert!(line.len() > MAX_FRAME_BYTES);
        assert!(decode_frame::<ServerMsg>(&line).is_err());
    }

    #[test]
    fn a_frame_at_the_cap_passes() {
        let overhead = encode_frame(
            1,
            &ServerMsg::Error {
                message: String::new(),
            },
        )
        .len();
        let message = "a".repeat(MAX_FRAME_BYTES - overhead);
        let line = encode_frame(1, &ServerMsg::Error { message });
        assert_eq!(line.len(), MAX_FRAME_BYTES);
        assert!(decode_frame::<ServerMsg>(&line).is_ok());
    }

    #[test]
    fn a_wire_report_keeps_every_field_and_writes_the_status_string() {
        for kind in ReportKind::ALL {
            let report = InboxReport {
                from: ralph_core::worker::Sender::parse("w1").unwrap(),
                at: "2026-01-01T00:00:00.5Z".parse().unwrap(),
                status: kind,
                text: "body".into(),
            };
            assert_eq!(
                WireReport::from(report),
                WireReport {
                    worker: "w1".into(),
                    at: "2026-01-01T00:00:00.500Z".into(),
                    status: kind.as_str().into(),
                    text: "body".into(),
                }
            );
        }
    }

    #[test]
    fn an_inbox_frame_with_an_unknown_status_decodes() {
        let line = r#"{"v":4,"id":0,"body":{"type":"inbox","thread":null,"unread":1,"report":{"worker":"w1","at":"now","status":"from-the-future","text":"hi"}}}"#;
        let body = decode_frame::<ServerMsg>(line).unwrap().body;
        assert!(matches!(
            body,
            ServerMsg::Inbox { report, .. } if report.status == "from-the-future"
        ));
    }

    #[test]
    fn inbox_push_preserves_large_reports_that_fit_in_one_frame() {
        let report = InboxReport::external(
            &ralph_core::worker::SourceName::parse("w").unwrap(),
            chrono::DateTime::UNIX_EPOCH,
            "a".repeat(MAX_FRAME_BYTES / 2),
        );
        let sent = WireReport::from(report.clone());
        let frame = inbox_frame(&SessionKey::Main, report, 1);
        assert!(matches!(frame, ServerMsg::Inbox { report: received, .. } if received == sent));
    }

    #[test]
    fn inbox_push_stays_within_the_frame_limit_for_escaped_and_multibyte_text() {
        let field = "\u{0000}".repeat(MAX_FRAME_BYTES / 5);
        let report = InboxReport {
            from: ralph_core::worker::Sender::parse("w").unwrap(),
            at: chrono::DateTime::UNIX_EPOCH,
            status: ReportKind::External,
            text: format!("{field}{}", "🦀".repeat(MAX_FRAME_BYTES / 4)),
        };
        let line = encode_frame(0, &inbox_frame(&SessionKey::Main, report, 1));
        assert!(line.len() <= MAX_FRAME_BYTES);
        let body = decode_frame::<ServerMsg>(&line).unwrap().body;
        assert!(matches!(body, ServerMsg::Inbox { report, .. } if report.text.ends_with('…')));
    }

    #[test]
    fn client_frame_thread_ref_is_a_plain_string() {
        let msg = ClientMsg::Send {
            thread: Some(ralph_core::chat_thread::ThreadRef::parse("auth fix").unwrap()),
            text: "hi".into(),
        };
        let value = serde_json::to_value(&msg).unwrap();
        assert_eq!(value["thread"], serde_json::json!("auth fix"));
        let decoded: ClientMsg = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, msg);
    }

    #[test]
    fn inbox_frame_thread_id_is_a_plain_string() {
        let id = ThreadId::parse("t1").unwrap();
        let report = InboxReport::external(
            &ralph_core::worker::SourceName::parse("w").unwrap(),
            chrono::DateTime::UNIX_EPOCH,
            "ok".into(),
        );
        let frame = inbox_frame(&SessionKey::Thread(id.clone()), report, 1);
        let value = serde_json::to_value(&frame).unwrap();
        assert_eq!(value["thread"], serde_json::json!("t1"));
        assert!(matches!(frame, ServerMsg::Inbox { thread: Some(t), .. } if t == id));
    }

    #[test]
    fn thread_cmd_json_is_unchanged() {
        let raw = r#"{"type":"thread","op":"pull","name":"auth fix"}"#;
        let msg: ClientMsg = serde_json::from_str(raw).unwrap();
        let back: serde_json::Value = serde_json::to_value(&msg).unwrap();
        assert_eq!(
            back,
            serde_json::json!({"type": "thread", "op": "pull", "name": "auth fix"})
        );
    }
}
