use super::*;
use ralph_core::chat_process::{Cache, Ctx, ProcessCell, SessionCost};
use ralph_core::chat_status::{WorkerActivity, WorkerState};
use ralph_core::program_status::{Kind, State};
use ralph_core::stream::blocks::FoundTool;
use ralph_core::turn_event::Wait;
use ralph_core::worker::ReportKind;
use ralph_core::workers_view::RowState;
use serde_json::json;

#[test]
fn hold_snapshot_round_trips() {
    let frame = ServerMsg::HoldProgress {
        workers: vec![ralph_core::chat_hold_progress::HoldProgress {
            id: WorkerId::parse("W1").unwrap(),
            harness: ralph_core::worker::HarnessId::Codex,
            model: ralph_core::worker::parse_display_model("openai/gpt-6"),
            activity: Some(ralph_core::worker::ActivityState::Running),
            rebase: Some((1, 2)),
            commits: Some(3),
            status: None,
        }],
    };
    let raw = encode_frame(9, &frame);
    let decoded = decode_frame::<ServerMsg>(&raw).unwrap();
    assert_eq!(
        serde_json::to_value(decoded.body).unwrap(),
        serde_json::to_value(&frame).unwrap()
    );
    let old = r#"{"v":22,"id":1,"body":{"type":"hold","thread":null,"line":"/hold"}}"#;
    assert!(matches!(
        decode_frame::<ClientMsg>(old).unwrap().body,
        ClientMsg::Hold {
            progress: false,
            ..
        }
    ));
    let mut value = serde_json::to_value(&frame).unwrap();
    value["workers"][0]["model"] = json!("bad\nmodel");
    let decoded: ServerMsg = serde_json::from_value(value.clone()).unwrap();
    let ServerMsg::HoldProgress { workers } = decoded else {
        panic!()
    };
    assert_eq!(workers[0].model, None);
    value["workers"][0]["id"] = json!("bad/id");
    assert!(serde_json::from_value::<ServerMsg>(value).is_err());
}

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
fn a_find_tools_result_over_the_limit_has_its_summaries_cut() {
    let tool = |name: &str| FoundTool {
        name: name.to_string(),
        score: None,
        summary: "s".repeat(MAX_FRAME_BYTES * 3 / 5),
    };
    let block = OutputBlock::tool_result(
        "mcp__mcptools__find_tools",
        false,
        ToolResultVariant::FindTools(FindToolsFound::Tools {
            tools: vec![tool("a"), tool("b")],
            fallback: None,
        }),
    );
    let frame = turn_frame(TurnEvent::Blocks(vec![block]));
    assert!(encode_frame(0, &frame).len() <= MAX_FRAME_BYTES);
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
        ServerMsg::Hello {
            proto: VERSION,
            meta: None,
            serve_id: ServeId::default(),
            head_seq: EventSeq::ZERO,
        },
        ServerMsg::Turn {
            event: TurnEvent::Busy(Wait::Tool),
        },
        ServerMsg::Turn {
            event: TurnEvent::Idle,
        },
        ServerMsg::TurnDone,
        ServerMsg::Unanswered,
        ServerMsg::Hold {
            line: "/hold w1".into(),
        },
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
            bar: None,
        },
        ServerMsg::Push {
            seq: EventSeq(1),
            event: PushEvent::Blocked {
                thread: Some(ThreadId::parse("side").unwrap()),
                label: None,
                worker: WorkerId::parse("w1").unwrap(),
                content: Some(content("r1", "Bash")),
            },
        },
        ServerMsg::Push {
            seq: EventSeq(2),
            event: PushEvent::Blocked {
                thread: None,
                label: None,
                worker: WorkerId::parse("w1").unwrap(),
                content: None,
            },
        },
        ServerMsg::ChatAsk {
            thread: None,
            label: None,
            content: content("r2", "tool"),
        },
        ServerMsg::Standing(standing(
            &[None, Some("side")],
            &[(Some("side"), "w1", content("r1", "Bash"))],
            &[(None, content("r2", "tool"))],
        )),
        ServerMsg::ThreadLive {
            open: vec![
                ThreadId::parse("t1").unwrap(),
                ThreadId::parse("t2").unwrap(),
            ],
            busy: vec![ThreadId::parse("t1").unwrap()],
            attached: vec![ThreadId::parse("t1").unwrap()],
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

fn worker_key(thread: Option<&str>, worker: &str) -> (Option<ThreadId>, WorkerId) {
    (
        thread.map(|s| ThreadId::parse(s).unwrap()),
        WorkerId::parse(worker).unwrap(),
    )
}

fn pushes(prev: &WorkerBlockedMap, now: &WorkerBlockedMap) -> Vec<serde_json::Value> {
    worker_blocked_pushes(prev, now, &ThreadLabel::of)
        .iter()
        .map(|event| serde_json::to_value(event).unwrap())
        .collect()
}

fn blocked_event(thread: Option<&str>, worker: &str, content: Option<BlockedContent>) -> Value {
    serde_json::to_value(PushEvent::Blocked {
        thread: thread.map(|s| ThreadId::parse(s).unwrap()),
        label: thread.map(|s| ThreadLabel::parse(s).unwrap()),
        worker: WorkerId::parse(worker).unwrap(),
        content,
    })
    .unwrap()
}

#[test]
fn blocked_frames_carry_the_label_and_keep_the_id() {
    let now = WorkerBlockedMap::from([(worker_key(Some("t4"), "w1"), content("r1", "Bash"))]);
    let frames = worker_blocked_pushes(&WorkerBlockedMap::new(), &now, &|_| {
        ThreadLabel::parse("Auth work").unwrap()
    });
    let frame = serde_json::to_value(&frames[0]).unwrap();
    assert_eq!(
        (&frame["thread"], &frame["label"]),
        (&Value::from("t4"), &Value::from("Auth work"))
    );
}

#[test]
fn a_blocked_frame_without_a_label_still_parses() {
    let line = r#"{"v":22,"id":0,"body":{"type":"push","seq":1,"event":{"kind":"blocked","thread":"t4","worker":"w1","content":null}}}"#;
    let frame = decode_frame::<ServerMsg>(line).unwrap();
    assert!(matches!(
        frame.body,
        ServerMsg::Push {
            seq: EventSeq(1),
            event: PushEvent::Blocked {
                thread: Some(_),
                label: None,
                ..
            }
        }
    ));
}

#[test]
fn blocked_pushes_report_new_changed_and_settled_requests() {
    let first = content("r1", "Bash");
    let second = content("r2", "Bash");
    let none = WorkerBlockedMap::new();
    let one = WorkerBlockedMap::from([(worker_key(None, "w1"), first.clone())]);
    assert_eq!(
        pushes(&none, &one),
        vec![blocked_event(None, "w1", Some(first.clone()))]
    );
    assert!(pushes(&one, &one).is_empty());
    let changed = WorkerBlockedMap::from([(worker_key(None, "w1"), second.clone())]);
    assert_eq!(
        pushes(&one, &changed),
        vec![blocked_event(None, "w1", Some(second))]
    );
    let side = WorkerBlockedMap::from([(worker_key(Some("side"), "w1"), first)]);
    assert_eq!(
        pushes(&side, &none),
        vec![blocked_event(Some("side"), "w1", None)]
    );
}

fn thread_id(thread: Option<&str>) -> Option<ThreadId> {
    thread.map(|s| ThreadId::parse(s).unwrap())
}

fn standing(
    covered: &[Option<&str>],
    blocks: &[(Option<&str>, &str, BlockedContent)],
    asks: &[(Option<&str>, BlockedContent)],
) -> Standing {
    Standing {
        covered: covered
            .iter()
            .map(|thread| Covered {
                thread: thread_id(*thread),
                label: thread.map(|s| ThreadLabel::parse(s).unwrap()),
            })
            .collect(),
        blocked: blocks
            .iter()
            .map(|(thread, worker, content)| StandingBlock {
                thread: thread_id(*thread),
                worker: WorkerId::parse(worker).unwrap(),
                content: content.clone(),
            })
            .collect(),
        asks: asks
            .iter()
            .map(|(thread, content)| StandingAsk {
                thread: thread_id(*thread),
                content: content.clone(),
            })
            .collect(),
    }
}

fn tref(s: &str) -> ThreadRef {
    ThreadRef::parse(s).unwrap()
}

fn client_messages() -> Vec<ClientMsg> {
    vec![
        ClientMsg::Hello { proto: VERSION },
        ClientMsg::Send {
            target: SendTarget::Attached,
            text: "hi".into(),
        },
        ClientMsg::Send {
            target: SendTarget::Main,
            text: "hi".into(),
        },
        ClientMsg::Send {
            target: SendTarget::Thread(tref("side")),
            text: "hi".into(),
        },
        ClientMsg::Thread(ThreadCmd::Merge {
            name: tref("side"),
            view: true,
            consent: Consent::No,
        }),
        ClientMsg::Cancel { thread: None },
        ClientMsg::Cancel {
            thread: Some(tref("side")),
        },
        ClientMsg::Status { thread: None },
        ClientMsg::Bar { thread: None },
        ClientMsg::Inbox {
            thread: Some(tref("side")),
            line: "/inbox 2".into(),
        },
        ClientMsg::Hold {
            thread: None,
            line: "/hold w1".into(),
            progress: false,
        },
        ClientMsg::Shutdown,
        ClientMsg::Standing,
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
    let line = encode_frame(5, &status_frame(&status, 3, Phase::Prompt));
    assert_eq!(
        line.trim_end(),
        r#"{"v":22,"id":5,"body":{"type":"status","report":{"state":{"Blocked":"Question"},"msg":"2 worker reports"},"unread":2,"blocked":["a","b"],"turns":3,"stage":0,"bar":{"label":{"name":"","thread":null,"alias":null,"resolved":null},"unread":2,"stage":0,"napping":false,"workers":[{"id":"b","state":{"Live":"Permission"}},{"id":"c","state":{"Live":"Running"}},{"id":"a","state":{"Live":"Permission"}}],"watches":[],"schedule":[],"process":null}}}"#
    );
}

#[test]
fn the_status_of_a_running_turn_is_working() {
    let frame = status_frame(&Status::default(), 0, Phase::Turn);
    let ServerMsg::Status { report, .. } = frame else {
        panic!("not a status frame");
    };
    assert_eq!(report.state, State::Working);
}

#[test]
fn thread_live_frames_round_trip_on_current_version() {
    let req = encode_frame(2, &ClientMsg::ThreadLive);
    assert_eq!(
        req.trim_end(),
        r#"{"v":22,"id":2,"body":{"type":"thread_live"}}"#
    );
    assert_eq!(
        decode_frame::<ClientMsg>(&req).unwrap().body,
        ClientMsg::ThreadLive
    );
    let reply = ServerMsg::ThreadLive {
        open: vec![ThreadId::parse("t1").unwrap()],
        busy: vec![ThreadId::parse("t1").unwrap()],
        attached: Vec::new(),
    };
    let line = encode_frame(2, &reply);
    assert_eq!(
        line.trim_end(),
        r#"{"v":22,"id":2,"body":{"type":"thread_live","open":["t1"],"busy":["t1"],"attached":[]}}"#
    );
    assert!(matches!(
        decode_frame::<ServerMsg>(&line).unwrap().body,
        ServerMsg::ThreadLive { open, busy, attached }
            if open.len() == 1 && busy.len() == 1 && attached.is_empty()
    ));
}

#[test]
fn the_stage_count_survives_a_status_round_trip() {
    let status = Status {
        stage: 3,
        ..Status::default()
    };
    let line = encode_frame(1, &status_frame(&status, 0, Phase::Prompt));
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
        r#"{"v":22,"id":4,"body":{"type":"cancel","thread":"side"}}"#
    );
}

#[test]
fn a_question_and_its_reply_survive_the_wire() {
    let ask = r#"{"v":22,"id":6,"body":{"type":"ask","ask":{"kind":"line","prompt":"Arm it? "}}}"#;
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
            format!(r#"{{"v":22,"id":7,"body":{{"type":"reply","answer":{json}}}}}"#)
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
        r#"{"v":22,"id":5,"body":{"type":"notice","text":"armed"}}"#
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
        r#"{"v":22,"id":3,"body":{"type":"turn","event":{"Busy":"Tool"}}}"#
    );
}

#[test]
fn a_close_ask_survives_the_wire() {
    let ask = r#"{"v":22,"id":8,"body":{"type":"close_ask","name":"side","thread":"t1","auto":"merge","id":1}}"#;
    let decoded = decode_frame::<ServerMsg>(ask).unwrap();
    assert_eq!(encode_frame(8, &decoded.body).trim_end(), ask);
    let settle = r#"{"v":22,"id":9,"body":{"type":"thread","op":"settle","name":"side","id":1,"consent":"Yes"}}"#;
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
        r#"{"v":22,"id":2,"body":{"type":"thread","op":"pull","name":"auth"}}"#
    );
}

#[test]
fn a_thread_command_parses_names_at_the_boundary() {
    let merge = ThreadCmd::Merge {
        name: tref("auth"),
        view: true,
        consent: Consent::No,
    };
    assert_eq!(
        merge.into_request(),
        ThreadRequest::Op(
            ThreadOp::Merge {
                name: tref("auth"),
                view: true
            },
            Consent::No
        )
    );
    assert!(serde_json::from_str::<ThreadCmd>(r#"{"op":"drop","name":"auth"}"#).is_err());
    assert!(serde_json::from_str::<ThreadCmd>(
        r#"{"op":"drop","name":"bad\u001b","consent":"Yes"}"#
    )
    .is_err());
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
        ThreadRequest::Op(
            ThreadOp::Open(OpenOpts {
                name: auth.clone(),
                new: false,
                auto: Some(AutoMode::Merge),
                model: None
            }),
            Consent::No
        )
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
        ServerMsg::Hello { proto, .. } if proto == VERSION
    ));
}

#[test]
fn hello_with_another_version_is_an_error_naming_both() {
    assert!(matches!(hello_reply(18), ServerMsg::Error { .. }));
    assert!(matches!(hello_reply(19), ServerMsg::Error { .. }));
    let ServerMsg::Error { message } = hello_reply(VERSION + 1) else {
        panic!("not an error");
    };
    assert!(message.contains(&(VERSION + 1).to_string()), "{message}");
    assert!(message.contains(&VERSION.to_string()), "{message}");
}

#[test]
fn another_version_is_refused_even_with_an_unknown_body() {
    let future = VERSION + 1;
    let line = format!(r#"{{"v":{future},"id":1,"body":{{"type":"from_the_future"}}}}"#);
    let error = decode_frame::<ClientMsg>(&line).unwrap_err();
    assert!(error.to_string().contains(&future.to_string()), "{error}");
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
    let line = r#"{"v":22,"id":0,"body":{"type":"push","seq":1,"event":{"kind":"inbox","thread":null,"unread":1,"report":{"worker":"w1","at":"now","status":"from-the-future","text":"hi"}}}}"#;
    let body = decode_frame::<ServerMsg>(line).unwrap().body;
    assert!(matches!(
        body,
        ServerMsg::Push {
            event: PushEvent::Inbox { report, .. },
            ..
        } if report.status == "from-the-future"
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
    let event = push_inbox_event(&SessionKey::Main, report, 1);
    assert!(matches!(event, PushEvent::Inbox { report: received, .. } if received == sent));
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
    let line = encode_frame(
        0,
        &ServerMsg::Push {
            seq: EventSeq(1),
            event: push_inbox_event(&SessionKey::Main, report, 1),
        },
    );
    assert!(line.len() <= MAX_FRAME_BYTES);
    let body = decode_frame::<ServerMsg>(&line).unwrap().body;
    assert!(matches!(
        body,
        ServerMsg::Push {
            event: PushEvent::Inbox { report, .. },
            ..
        } if report.text.ends_with('…')
    ));
}

#[test]
fn client_frame_thread_ref_is_a_plain_string() {
    let msg = ClientMsg::Send {
        target: SendTarget::Thread(ralph_core::chat_thread::ThreadRef::parse("auth fix").unwrap()),
        text: "hi".into(),
    };
    let value = serde_json::to_value(&msg).unwrap();
    assert_eq!(value["target"], serde_json::json!({"thread": "auth fix"}));
    let decoded: ClientMsg = serde_json::from_value(value).unwrap();
    assert_eq!(decoded, msg);
    for (target, wire) in [
        (SendTarget::Attached, "attached"),
        (SendTarget::Main, "main"),
    ] {
        let msg = ClientMsg::Send {
            target,
            text: "hi".into(),
        };
        assert_eq!(serde_json::to_value(&msg).unwrap()["target"], wire);
    }
}

#[test]
fn inbox_frame_thread_id_is_a_plain_string() {
    let id = ThreadId::parse("t1").unwrap();
    let report = InboxReport::external(
        &ralph_core::worker::SourceName::parse("w").unwrap(),
        chrono::DateTime::UNIX_EPOCH,
        "ok".into(),
    );
    let event = push_inbox_event(&SessionKey::Thread(id.clone()), report, 1);
    let value = serde_json::to_value(&event).unwrap();
    assert_eq!(value["thread"], serde_json::json!("t1"));
    assert!(matches!(event, PushEvent::Inbox { thread: Some(t), .. } if t == id));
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

#[test]
fn the_status_frame_carries_the_session_cost() {
    let status = Status {
        process: Some(ProcessCell {
            turn: 1,
            max_turns: 9,
            ctx: Ctx::Percent(40),
            cache: Cache::Cold,
            reset: None,
            shift: None,
            cost: Some(SessionCost {
                total: 1.5,
                delta: Some(0.25),
                missing: false,
            }),
        }),
        ..Status::default()
    };
    let line = encode_frame(1, &status_frame(&status, 0, Phase::Prompt));
    let frame: Value = serde_json::from_str(&line).unwrap();
    let bar: Bar = serde_json::from_value(frame["body"]["bar"].clone()).unwrap();
    assert_eq!(Status::from(bar), status);
    assert_eq!(
        frame["body"]["bar"]["process"]["cost"],
        json!([1.5, 0.25, false])
    );
}

#[test]
fn v11_hello_and_envelopes_are_rejected() {
    assert!(matches!(hello_reply(11), ServerMsg::Error { .. }));
    assert!(
        decode_frame::<ClientMsg>(r#"{"v":11,"id":1,"body":{"type":"hello","proto":11}}"#).is_err()
    );
    assert!(
        decode_frame::<ServerMsg>(r#"{"v":11,"id":1,"body":{"type":"hello","proto":11}}"#).is_err()
    );
}

#[test]
fn call_tool_turn_frame_round_trips_json() {
    use ralph_core::stream::blocks::{
        CallToolInvocation, CallToolPermissions, CallToolResult, CatalogToolName,
        ToolInvocationVariant,
    };
    let target = CatalogToolName::parse("linear_issue_get").unwrap();
    let blocks = vec![
        OutputBlock::tool_invocation(
            "mcp__mcptools__call_tool",
            ToolInvocationVariant::CallTool(CallToolInvocation {
                target: target.clone(),
                permissions: CallToolPermissions {
                    allow_writes: true,
                    allow_spend: false,
                },
                summary: Some("Lookup".into()),
            }),
        ),
        OutputBlock::tool_result(
            "mcp__mcptools__call_tool",
            false,
            ToolResultVariant::CallTool(CallToolResult {
                target,
                content: Some("done".into()),
                truncated: false,
            }),
        ),
    ];
    let line = encode_frame(
        3,
        &ServerMsg::Turn {
            event: TurnEvent::Blocks(blocks.clone()),
        },
    );
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap(),
        json!({"v":22,"id":3,"body":{"type":"turn","event":{"Blocks":[
            {"type":"tool_invocation", "tool_name":"mcp__mcptools__call_tool", "invocation_type":"call_tool", "target":"linear_issue_get", "permissions":{"allow_writes":true,"allow_spend":false}, "summary":"Lookup"},
            {"type":"tool_result", "tool_name":"mcp__mcptools__call_tool", "is_error":false, "result_type":"call_tool", "target":"linear_issue_get", "content":"done", "truncated":false}
        ]}}})
    );
    let ServerMsg::Turn {
        event: TurnEvent::Blocks(decoded),
    } = decode_frame::<ServerMsg>(&line).unwrap().body
    else {
        panic!("expected blocks")
    };
    assert_eq!(decoded, blocks);
}

#[test]
fn call_tool_frame_clips_utf8_and_keeps_target() {
    use ralph_core::stream::blocks::{CallToolResult, CatalogToolName};
    let target = CatalogToolName::parse("linear_issue_get").unwrap();
    let block = OutputBlock::tool_result(
        "mcp__mcptools__call_tool",
        false,
        ToolResultVariant::CallTool(CallToolResult {
            target: target.clone(),
            content: Some("é".repeat(MAX_FRAME_BYTES)),
            truncated: false,
        }),
    );
    let line = encode_frame(4, &turn_frame(TurnEvent::Blocks(vec![block])));
    assert!(line.len() <= MAX_FRAME_BYTES);
    let ServerMsg::Turn {
        event: TurnEvent::Blocks(blocks),
    } = decode_frame::<ServerMsg>(&line).unwrap().body
    else {
        panic!("expected blocks")
    };
    let OutputBlock::ToolResult(result) = &blocks[0] else {
        panic!("expected result")
    };
    let ToolResultVariant::CallTool(result) = &result.variant else {
        panic!("expected catalog result")
    };
    assert_eq!(result.target, target);
    assert!(result.truncated);
    assert!(result.content.as_deref().unwrap().ends_with('…'));
}

mod worker;

#[test]
fn v22_tour_round_trips() {
    let ask = ClientMsg::Tour {
        thread: Some(tref("side")),
        worker: WorkerId::parse("w1").unwrap(),
    };
    let line = encode_frame(3, &ask);
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap(),
        json!({"v": 22, "id": 3, "body": {"type": "tour", "thread": "side", "worker": "w1"}})
    );
    assert_eq!(decode_frame::<ClientMsg>(&line).unwrap().body, ask);
    for (frame, body) in [
        (
            ServerMsg::TourStarted {
                harness: "codex".into(),
                model: "gpt-6".into(),
                tools: true,
            },
            json!({"type": "tour_started", "harness": "codex", "model": "gpt-6", "tools": true}),
        ),
        (
            ServerMsg::TourDone {
                usage: "codex · gpt-6 · tokens unknown · no price".into(),
                notices: vec!["Plan skipped.".into()],
            },
            json!({"type": "tour_done", "usage": "codex · gpt-6 · tokens unknown · no price", "notices": ["Plan skipped."]}),
        ),
        (
            ServerMsg::TourStopped(TourEnding::Failed {
                message: "bad story".into(),
                usage: Some("codex · gpt-6 · no price".into()),
            }),
            json!({"type": "tour_stopped", "ending": "failed", "message": "bad story", "usage": "codex · gpt-6 · no price"}),
        ),
    ] {
        let line = encode_frame(3, &frame);
        assert_eq!(
            serde_json::from_str::<Value>(&line).unwrap(),
            json!({"v": 22, "id": 3, "body": body})
        );
        let decoded = decode_frame::<ServerMsg>(&line).unwrap();
        assert_eq!(serde_json::to_value(decoded.body).unwrap(), body);
    }
    for worker in ["../w1", ""] {
        let bad =
            json!({"v": 22, "id": 3, "body": {"type": "tour", "thread": null, "worker": worker}});
        assert!(decode_frame::<ClientMsg>(&bad.to_string()).is_err());
    }
}

#[test]
fn v22_every_tour_ending_round_trips() {
    let stopped = |body: Value| json!({"v": 22, "id": 3, "body": body}).to_string();
    for body in [
        json!({"type": "tour_stopped", "ending": "failed", "message": "bad story", "usage": "no price"}),
        json!({"type": "tour_stopped", "ending": "failed", "message": "no writer", "usage": null}),
        json!({"type": "tour_stopped", "ending": "cancelled_before_writer"}),
        json!({"type": "tour_stopped", "ending": "cancelled_after_writer", "usage": "no price"}),
    ] {
        let decoded = decode_frame::<ServerMsg>(&stopped(body.clone())).unwrap();
        assert_eq!(serde_json::to_value(decoded.body).unwrap(), body);
    }
    for body in [
        json!({"type": "tour_stopped", "ending": "cancelled"}),
        json!({"type": "tour_stopped", "ending": "cancelled_after_writer"}),
        json!({"type": "tour_failed", "message": "stopped", "usage": null, "cancelled": true}),
    ] {
        assert!(decode_frame::<ServerMsg>(&stopped(body)).is_err());
    }
}

mod chat_tools;
mod remote_io;
mod v14;
mod v15;
mod v16;
mod v17;
mod v21;
