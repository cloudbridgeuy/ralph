use super::hold::fill_prompt;
use super::*;
use ralph_core::chat_send_it::SendItCommand;
use ralph_core::chat_status::{route_input, EmptySubmit};
use ralph_core::chat_thread::{AutoMode, ThreadId, ThreadLabel};
use ralph_core::chat_thread_cmd::CLOSE_IN_MAIN;
use ralph_core::program_status::{Report, State};
use ralph_core::serve_close::{CloseId, Consent};
use ralph_core::serve_event_log::EventSeq;
use ralph_core::stream::blocks::{
    OutputBlock, ToolInvocationBlock, ToolInvocationVariant, ToolResultBlock, ToolResultVariant,
};
use ralph_core::worker::{
    BlockedContent, PermissionOption, Report as WorkerReport, ReportStatus, WorkerId,
};
use ralph_server::chat::serve_proto::{decode_frame, PushEvent};
use reedline::Reedline;
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::Instant;

pub(super) use dial::{at, sock_path};

fn event() -> TurnEvent {
    TurnEvent::Warning("hi".into())
}

#[test]
fn a_turn_event_is_rendered() {
    let step = on_frame(ServerMsg::Turn { event: event() });
    assert_eq!(step, Step::Render(event()));
}

fn kept_block() -> OutputBlock {
    OutputBlock::Separator
}

fn bash_blocks() -> Vec<OutputBlock> {
    vec![
        OutputBlock::ToolInvocation(ToolInvocationBlock {
            tool_name: "Bash".into(),
            variant: ToolInvocationVariant::Bash {
                command: "ls".into(),
                description: None,
            },
        }),
        OutputBlock::ToolResult(ToolResultBlock {
            tool_name: "Bash".into(),
            is_error: false,
            variant: ToolResultVariant::Bash {
                content: Some("out".into()),
                truncated: false,
            },
        }),
    ]
}

#[test]
fn without_a_terminal_tool_blocks_are_dropped_and_other_blocks_stay() {
    let mut blocks = vec![kept_block()];
    blocks.extend(bash_blocks());
    assert_eq!(remote_blocks(blocks, false), vec![kept_block()]);
}

#[test]
fn on_a_terminal_every_block_stays() {
    let mut blocks = vec![kept_block()];
    blocks.extend(bash_blocks());
    assert_eq!(remote_blocks(blocks.clone(), true), blocks);
}

#[test]
fn a_prefill_frame_fills_the_next_prompt_line() {
    let step = on_frame(ServerMsg::Prefill {
        line: "/send-it go".into(),
    });
    assert_eq!(step, Step::Prefill("/send-it go".into()));
}

#[test]
fn turn_done_finishes_the_turn() {
    assert_eq!(on_frame(ServerMsg::TurnDone), Step::Finished);
}

#[test]
fn inbox_push_displays_the_session_report_as_a_notice() {
    for (thread, label) in [(None, "main"), (Some("side"), "side")] {
        let frame = serde_json::json!({"v": VERSION, "id": 0, "body": {
            "type": "push", "seq": 1, "event": {
                "kind": "inbox", "thread": thread, "unread": 3,
                "report": {"worker": "w1", "status": "done", "at": "now", "text": "tests\npassed"}
            }
        }});
        let step = decode_frame::<ServerMsg>(&frame.to_string()).map(|frame| on_frame(frame.body));
        assert_eq!(
            step,
            Ok(plain(&format!("{label}/w1 done (3 unread): tests passed")))
        );
    }
}

fn plain(line: &str) -> Step {
    Step::Push(Push {
        line: line.into(),
        needs_user: None,
    })
}

fn inbox_step(status: &str) -> Result<Step, String> {
    let frame = serde_json::json!({"v": VERSION, "id": 0, "body": {
        "type": "push", "seq": 1, "event": {
            "kind": "inbox", "thread": null, "unread": 1,
            "report": {"worker": "w1", "status": status, "at": "1970-01-01T00:00:00Z", "text": "hi"}
        }
    }});
    decode_frame::<ServerMsg>(&frame.to_string())
        .map(|frame| on_frame(frame.body))
        .map_err(|e| e.to_string())
}

#[test]
fn an_inbox_push_that_needs_the_user_carries_the_report_to_alert_on() {
    for status in [ReportStatus::Blocked, ReportStatus::Question] {
        let name = status.as_str();
        assert_eq!(
            inbox_step(name),
            Ok(Step::Push(Push {
                line: format!("main/w1 {name} (1 unread): hi"),
                needs_user: Some(WorkerReport::from_worker(
                    &ralph_core::worker::WorkerId::parse("w1").unwrap(),
                    chrono::DateTime::UNIX_EPOCH,
                    status,
                    "hi".into()
                )),
            }))
        );
    }
}

#[test]
fn an_inbox_push_that_informs_or_has_an_unknown_status_is_a_plain_notice() {
    for status in ["done", "check", "report", "failed", "from-the-future"] {
        assert_eq!(
            inbox_step(status),
            Ok(plain(&format!("main/w1 {status} (1 unread): hi"))),
            "{status}"
        );
    }
}

#[test]
fn an_error_frame_fails_the_turn() {
    let step = on_frame(ServerMsg::Error {
        message: "busy".into(),
    });
    assert_eq!(step, Step::Failed("busy".into()));
}

#[test]
fn frames_that_do_not_belong_mid_turn_are_ignored() {
    let status = ServerMsg::Status {
        report: Report {
            state: State::Idle,
            msg: None,
        },
        unread: 0,
        blocked: Vec::new(),
        turns: 0,
        stage: 0,
        bar: None,
    };
    for msg in [
        ralph_server::chat::serve_proto::hello_reply(VERSION),
        ServerMsg::Done {
            message: "ok".into(),
        },
        status,
    ] {
        assert_eq!(on_frame(msg), Step::Ignored);
    }
}

#[test]
fn a_blocked_push_becomes_a_notice() {
    let content = BlockedContent {
        request_id: "r1".into(),
        tool: "Bash".into(),
        summary: "ls".into(),
        options: vec![
            PermissionOption {
                option_id: "a".into(),
                name: "Allow".into(),
                kind: "allow_once".into(),
            },
            PermissionOption {
                option_id: "b".into(),
                name: "Deny".into(),
                kind: "reject_once".into(),
            },
        ],
        pending: Vec::new(),
    };
    let raised = on_frame(ServerMsg::Push {
        seq: EventSeq(1),
        event: PushEvent::Blocked {
            thread: Some(ThreadId::parse("side").unwrap()),
            label: None,
            worker: WorkerId::parse("w1").unwrap(),
            content: Some(content),
        },
    });
    assert_eq!(
        raised,
        plain("\u{2502} Permission (side/w1 \u{b7} Bash): ls\n\u{2502}   /answer w1 r1 a|b")
    );
    let settled = on_frame(ServerMsg::Push {
        seq: EventSeq(2),
        event: PushEvent::Blocked {
            thread: None,
            label: None,
            worker: WorkerId::parse("w1").unwrap(),
            content: None,
        },
    });
    assert_eq!(settled, plain("w1 permission settled"));
}

fn blocked_by(worker: &str) -> ServerMsg {
    ServerMsg::Push {
        seq: EventSeq(1),
        event: PushEvent::Blocked {
            thread: None,
            label: None,
            worker: WorkerId::parse(worker).unwrap(),
            content: Some(BlockedContent {
                request_id: "r1".into(),
                tool: "mcp__mcptools__execute".into(),
                summary: "run".into(),
                options: Vec::new(),
                pending: Vec::new(),
            }),
        },
    }
}

fn chat_ask_frame() -> ServerMsg {
    ServerMsg::ChatAsk {
        thread: None,
        label: None,
        content: BlockedContent {
            request_id: "r1".into(),
            tool: "mcp__mcptools__execute".into(),
            summary: "run".into(),
            options: Vec::new(),
            pending: Vec::new(),
        },
    }
}

#[test]
fn an_at_chat_blocked_frame_is_not_a_plain_push() {
    assert!(!matches!(on_frame(chat_ask_frame()), Step::Push(_)));
}

#[test]
fn a_worker_blocked_frame_stays_a_push() {
    assert!(matches!(on_frame(blocked_by("w1")), Step::Push(_)));
}

#[test]
fn a_blocked_line_prefers_the_label() {
    let pushed = on_frame(ServerMsg::Push {
        seq: EventSeq(1),
        event: PushEvent::Blocked {
            thread: Some(ThreadId::parse("t4").unwrap()),
            label: Some(ThreadLabel::parse("Auth work").unwrap()),
            worker: WorkerId::parse("w1").unwrap(),
            content: None,
        },
    });
    assert_eq!(pushed, plain("Auth work/w1 permission settled"));
}

#[test]
fn wait_step_cancels_once_and_exits_when_terminated() {
    assert_eq!(wait_step(false, true, false), WaitStep::SendCancel);
    assert_eq!(wait_step(false, true, true), WaitStep::Continue);
    assert_eq!(wait_step(false, false, false), WaitStep::Continue);
    assert_eq!(wait_step(false, false, true), WaitStep::Continue);
    assert_eq!(wait_step(true, false, false), WaitStep::Exit);
    assert_eq!(wait_step(true, true, false), WaitStep::Exit);
    assert_eq!(wait_step(true, true, true), WaitStep::Exit);
}

#[test]
fn prompt_step_sends_lines_and_ignores_other_signals() {
    assert_eq!(
        prompt_step(Signal::Success("hi".into()), false),
        PromptStep::Send("hi".into())
    );
    assert_eq!(prompt_step(Signal::CtrlC, false), PromptStep::Continue);
    assert_eq!(
        prompt_step(Signal::ExternalBreak(String::new()), false),
        PromptStep::Continue
    );
}

#[test]
fn ctrl_d_on_connect_is_a_user_quit() {
    assert_eq!(
        prompt_step(Signal::CtrlD, false),
        PromptStep::Exit(Departure::UserQuit)
    );
}

#[test]
fn a_signal_on_connect_is_not_a_user_quit() {
    for signal in [
        Signal::CtrlC,
        Signal::CtrlD,
        Signal::ExternalBreak("draft".into()),
        Signal::Success("hi".into()),
    ] {
        assert_eq!(
            prompt_step(signal, true),
            PromptStep::Exit(Departure::Restart)
        );
    }
}

#[test]
fn a_missing_or_refused_socket_is_retried() {
    for kind in [
        io::ErrorKind::NotFound,
        io::ErrorKind::ConnectionRefused,
        io::ErrorKind::UnexpectedEof,
        io::ErrorKind::ConnectionReset,
        io::ErrorKind::BrokenPipe,
        io::ErrorKind::NotConnected,
    ] {
        assert_eq!(
            dial_step(kind, 0),
            DialStep::Retry(DIAL_FIRST_DELAY),
            "{kind:?}"
        );
    }
}

#[test]
fn other_dial_errors_fail_at_once() {
    for kind in [
        io::ErrorKind::PermissionDenied,
        io::ErrorKind::InvalidInput,
        io::ErrorKind::InvalidData,
        io::ErrorKind::Other,
    ] {
        assert_eq!(dial_step(kind, 0), DialStep::Fail, "{kind:?}");
    }
}

#[test]
fn the_dial_delay_doubles_up_to_the_cap() {
    let millis = |failures| match dial_step(io::ErrorKind::NotFound, failures) {
        DialStep::Retry(delay) => delay.as_millis(),
        DialStep::Fail => 0,
    };
    let delays = [0, 1, 2, 3, 4, 5, 6, u32::MAX].map(millis);
    assert_eq!(delays, [250, 500, 1000, 2000, 4000, 5000, 5000, 5000]);
}

fn loss_of(error: Box<dyn Error>) -> Option<Loss> {
    error.downcast_ref::<Loss>().copied()
}

#[test]
fn a_failed_write_is_unsent() {
    let (session, _server) = pair_session(Duration::from_millis(20));
    session.end_session();
    let error = session.write(&ClientMsg::Shutdown).unwrap_err();
    assert_eq!(loss_of(error), Some(Loss::Unsent));
}

#[test]
fn a_closed_read_is_unanswered() {
    let (session, server) = pair_session(Duration::from_millis(20));
    server.shutdown(Shutdown::Write).unwrap();
    let error = session
        .read_frame_with(None, || false)
        .map(|_| ())
        .unwrap_err();
    assert_eq!(loss_of(error), Some(Loss::Unanswered));
}

#[test]
fn only_an_unsent_line_on_a_restored_attachment_is_resent() {
    use AfterReconnect::{NotResent, Resend};
    use Reattach::{FellBackToMain, Restored};
    for (loss, reattach, expected) in [
        (Loss::Unsent, Restored, Resend),
        (Loss::Unsent, FellBackToMain, NotResent),
        (Loss::Unanswered, Restored, NotResent),
        (Loss::Unanswered, FellBackToMain, NotResent),
    ] {
        assert_eq!(after_reconnect(loss, reattach), expected);
    }
}

#[test]
fn a_thread_that_is_not_open_falls_back_to_main() {
    let (session, mut server) = pair_session(Duration::from_millis(20));
    *session.attached.borrow_mut() = Some(ThreadRef::parse("side").unwrap());
    let done = ServerMsg::Done {
        message: "attached".into(),
    };
    let closed = ServerMsg::Error {
        message: "side is not open".into(),
    };
    for (id, reply) in [&done, &closed, &done].into_iter().enumerate() {
        server
            .write_all(encode_frame(id as u64, reply).as_bytes())
            .unwrap();
    }
    let reattach = session.reattach(|| false).unwrap();
    assert_eq!(reattach, Some(Reattach::FellBackToMain));
    assert_eq!(*session.attached.borrow(), None);
    let sent: Vec<ClientMsg> = BufReader::new(server)
        .lines()
        .take(3)
        .map(|line| decode_frame(&line.unwrap()).unwrap().body)
        .collect();
    let side = || ThreadRef::parse("side").unwrap();
    assert_eq!(
        sent,
        [
            ClientMsg::Thread(ThreadCmd::Switch { name: side() }),
            ClientMsg::Status {
                thread: Some(side())
            },
            ClientMsg::Thread(ThreadCmd::Main),
        ]
    );
}

#[test]
fn read_prompt_until_stops_on_interrupted_when_terminated() {
    let mut calls = 0;
    let flag = std::cell::Cell::new(false);
    let stopped = read_prompt_until(
        || {
            calls += 1;
            if calls == 1 {
                flag.set(true);
                Err(io::Error::from(io::ErrorKind::Interrupted))
            } else {
                Ok("unreachable")
            }
        },
        || flag.get(),
    )
    .unwrap();
    assert_eq!(stopped, None);
    assert_eq!(calls, 1);

    let mut retries = 0;
    let resumed = read_prompt_until(
        || {
            retries += 1;
            if retries < 3 {
                Err(io::Error::from(io::ErrorKind::Interrupted))
            } else {
                Ok("ok")
            }
        },
        || false,
    )
    .unwrap();
    assert_eq!(resumed, Some("ok"));
    assert_eq!(retries, 3);

    let mut skipped_calls = 0;
    let skipped = read_prompt_until(
        || {
            skipped_calls += 1;
            Ok("unreachable")
        },
        || true,
    )
    .unwrap();
    assert_eq!(skipped, None);
    assert_eq!(skipped_calls, 0);
}

pub(super) const BIGGER_THAN_ANY_SOCKET_BUFFER: usize = 300 * 1024;

pub(super) struct NoopSink;

impl TurnSink for NoopSink {
    fn emit(&self, _event: TurnEvent) {}
}

pub(super) fn pair_session(timeout: Duration) -> (RemoteSession, UnixStream) {
    let (client, server) = UnixStream::pair().unwrap();
    client.set_read_timeout(Some(timeout)).unwrap();
    let session = RemoteSession {
        socket: at(Path::new("/nonexistent/serve.sock")),
        pair: None,
        pane: 0,
        stream: Arc::new(Mutex::new(Wire::new(client))),
        next_id: Cell::new(1),
        lost: Cell::default(),
        turns: Cell::new(0),
        attached: RefCell::new(None),
        web: RefCell::default(),
        sink: Box::new(NoopSink),
        stdout_is_tty: false,
        alert: Alerts::off(),
        editor: Vec::new(),
        prefill: RefCell::new(None),
        stash: DraftStash::default(),
        auto_hold: RefCell::default(),
        unanswered: Cell::default(),
        config: AppConfig::default(),
        shell: RefCell::default(),
        prepared: RefCell::default(),
        typing: typing::Typing::default(),
        shown: display::Shown::default(),
    };
    (session, server)
}

#[test]
fn read_frame_with_returns_none_when_terminated_without_reading() {
    let (session, mut server) = pair_session(Duration::from_millis(20));
    server
        .write_all(encode_frame(1, &ServerMsg::TurnDone).as_bytes())
        .unwrap();
    let cancel = CancelToken::default();
    cancel.cancel();
    let mut sent = false;
    let frame = session
        .read_frame_with(Some((&cancel, &mut sent)), || true)
        .unwrap();
    assert!(frame.is_none());
    assert!(!sent);
}

#[test]
fn read_frame_with_exits_after_poll_timeout_when_terminated_flips() {
    let (session, _server) = pair_session(Duration::from_millis(5));
    let checks = Cell::new(0u8);
    let cancel = CancelToken::default();
    let mut sent = false;
    let frame = session
        .read_frame_with(Some((&cancel, &mut sent)), || {
            let n = checks.get() + 1;
            checks.set(n);
            n >= 2
        })
        .unwrap();
    assert!(frame.is_none());
    assert!(!sent);
    assert_eq!(checks.get(), 2);
}

fn route(line: &str) -> Route {
    route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new())
}

fn request(line: &str) -> Option<Result<ThreadCmd, String>> {
    thread_request(&route(line), Consent::No)
}

#[test]
fn status_summary_lists_unread_and_blocked_workers() {
    let blocked = vec!["a".to_string(), "b".to_string()];
    assert_eq!(
        status_summary(None, State::Idle, 2, &blocked, 0),
        "main: idle, 2 unread, blocked: a, b"
    );
    assert_eq!(
        status_summary(Some("fix"), State::Working, 0, &[], 3),
        "fix: working, 0 unread, stage 3"
    );
}

#[test]
fn thread_lines_map_to_frames() {
    let name = |n: &str| ThreadRef::parse(n).unwrap();
    let cases = [
        ("/thread main", ThreadCmd::Main),
        (
            "/thread switch fix",
            ThreadCmd::Switch { name: name("fix") },
        ),
        ("/thread pull fix", ThreadCmd::Pull { name: name("fix") }),
        ("/thread park fix", ThreadCmd::Park { name: name("fix") }),
        (
            "/thread revive fix",
            ThreadCmd::Revive { name: name("fix") },
        ),
        (
            "/thread drop fix",
            ThreadCmd::Drop {
                name: name("fix"),
                consent: Consent::No,
            },
        ),
        (
            "/thread merge fix --view",
            ThreadCmd::Merge {
                name: name("fix"),
                view: true,
                consent: Consent::No,
            },
        ),
        (
            "/thread open fix --model opus",
            ThreadCmd::Open {
                name: name("fix"),
                new: false,
                model: Some("opus".to_string()),
                auto: None,
            },
        ),
    ];
    for (line, cmd) in cases {
        assert_eq!(request(line), Some(Ok(cmd)), "{line}");
    }
}

#[test]
fn bad_thread_lines_are_refused_and_ls_and_other_lines_have_no_thread_frame() {
    assert_eq!(request("/thread ls"), None);
    assert_eq!(request("/thread ls --merged"), None);
    assert!(matches!(request("/thread switch"), Some(Err(_))));
    assert_eq!(request("hello"), None);
}

#[test]
fn switch_and_main_move_the_attached_thread() {
    let tref = |s: &str| ThreadRef::parse(s).unwrap();
    let switch = ThreadCmd::Switch { name: tref("fix") };
    assert_eq!(attached_after(None, &switch), Some(tref("fix")));
    assert_eq!(attached_after(Some(tref("fix")), &ThreadCmd::Main), None);
    let pull = ThreadCmd::Pull { name: tref("x") };
    assert_eq!(attached_after(Some(tref("fix")), &pull), Some(tref("fix")));
}

#[test]
fn only_server_refusals_keep_the_chat_open() {
    assert!(keeps_chat_open(&Refused("main is busy".into())));
    let closed: Box<dyn Error> = "ralph serve closed the connection".into();
    assert!(!keeps_chat_open(&*closed));
}

#[test]
fn a_terminated_client_sends_no_reply() {
    assert_eq!(question_reply(Some("y".into()), true), None);
    assert_eq!(question_reply(None, true), None);
}

#[test]
fn ctrl_c_at_a_prompt_sends_the_quit_reply() {
    assert_eq!(question_reply(None, false), Some(AskReply::Line(None)));
    assert_eq!(
        question_reply(Some("y".into()), false),
        Some(AskReply::Line(Some("y".into())))
    );
}

#[test]
fn ctrl_c_at_a_question_sends_no_cancel() {
    let sent = cancel_sent_after_question(false, false, true);
    assert_eq!(wait_step(false, true, sent), WaitStep::Continue);
}

#[test]
fn ctrl_c_before_a_question_still_sends_its_cancel() {
    let sent = cancel_sent_after_question(false, true, true);
    assert_eq!(wait_step(false, true, sent), WaitStep::SendCancel);
}

#[test]
fn a_question_frame_asks_and_a_notice_frame_shows() {
    let ask = ServerMsg::Ask {
        ask: AskKind::Line {
            prompt: "Arm it? ".into(),
        },
    };
    assert_eq!(on_frame(ask), Step::Question("Arm it? ".into()));
    let notice = ServerMsg::Notice {
        text: "armed".into(),
    };
    assert_eq!(on_frame(notice), plain("armed"));
}

#[test]
fn a_remote_send_it_line_becomes_a_send_it_frame() {
    let side = ThreadRef::parse("side").unwrap();
    let frame = |line: &str| send_it_request(&route(line), Some(side.clone()), 90);
    assert_eq!(
        frame("/send-it status"),
        Some(ClientMsg::SendIt {
            thread: Some(side.clone()),
            command: SendItCommand::Status,
            width: 90,
        })
    );
    assert!(matches!(
        frame("/send-it save nightly"),
        Some(ClientMsg::SendIt {
            command: SendItCommand::Save { .. },
            ..
        })
    ));
    assert!(matches!(
        frame("/send-it ship it"),
        Some(ClientMsg::SendIt {
            command: SendItCommand::Propose(_),
            ..
        })
    ));
    assert!(matches!(
        frame("/send-it edit"),
        Some(ClientMsg::SendIt {
            command: SendItCommand::Edit,
            ..
        })
    ));
    assert!(matches!(
        frame("/send-it go"),
        Some(ClientMsg::SendIt {
            command: SendItCommand::Go,
            ..
        })
    ));
    assert!(frame("hello").is_none());
}

#[test]
fn a_prefill_is_skipped_when_the_prompt_buffer_is_not_empty() {
    let mut editor = Reedline::create();
    editor.run_edit_commands(&[reedline::EditCommand::InsertString("my draft".to_string())]);
    fill_prompt(&mut editor, Some("/send-it go"));
    assert_eq!(editor.current_buffer_contents(), "my draft");
}

#[test]
fn a_prefill_is_inserted_when_the_prompt_buffer_is_empty() {
    let mut editor = Reedline::create();
    fill_prompt(&mut editor, Some("/send-it go"));
    assert_eq!(editor.current_buffer_contents(), "/send-it go");
}

fn close_id() -> CloseId {
    serde_json::from_str("1").unwrap()
}

pub(super) fn read_client(server: &mut UnixStream) -> ClientMsg {
    let mut line = String::new();
    BufReader::new(server.try_clone().unwrap())
        .read_line(&mut line)
        .unwrap();
    decode_frame::<ClientMsg>(line.trim_end()).unwrap().body
}

#[test]
fn thread_close_sends_the_attached_name() {
    let (session, mut server) = pair_session(Duration::from_secs(5));
    *session.attached.borrow_mut() = Some(ThreadRef::parse("side").unwrap());
    let reply = ServerMsg::CloseAsk {
        name: ThreadLabel::parse("side").unwrap(),
        thread: ThreadId::parse("t1").unwrap(),
        auto: AutoMode::Merge,
        id: close_id(),
    };
    let peer = std::thread::spawn(move || {
        let sent = read_client(&mut server);
        server
            .write_all(encode_frame(1, &reply).as_bytes())
            .unwrap();
        sent
    });
    let closed = session.request_close(Ok(Some(AutoMode::Merge))).unwrap();
    assert!(matches!(closed, close::Closed::Offer { .. }));
    assert_eq!(
        peer.join().unwrap(),
        ClientMsg::Thread(ThreadCmd::Close {
            name: ThreadRef::parse("side").unwrap(),
            auto: Some(AutoMode::Merge),
        })
    );
    session.attached.take();
    let in_main = session.request_close(Ok(None)).unwrap();
    assert!(matches!(in_main, close::Closed::Said(text) if text == CLOSE_IN_MAIN));
}

fn offer_reply() -> ServerMsg {
    ServerMsg::CloseAsk {
        name: ThreadLabel::parse("side").unwrap(),
        thread: ThreadId::parse("t1").unwrap(),
        auto: AutoMode::Merge,
        id: close_id(),
    }
}

fn close_with(reply: ServerMsg) -> Option<ThreadRef> {
    let (session, mut server) = pair_session(Duration::from_secs(5));
    *session.attached.borrow_mut() = Some(ThreadRef::parse("side").unwrap());
    let peer = std::thread::spawn(move || {
        read_client(&mut server);
        server
            .write_all(encode_frame(1, &reply).as_bytes())
            .unwrap();
    });
    let _ = session.request_close(Ok(Some(AutoMode::Merge)));
    peer.join().unwrap();
    let attached = session.attached.borrow().clone();
    attached
}

#[test]
fn an_offered_close_returns_the_client_to_main() {
    assert_eq!(close_with(offer_reply()), None);
}

#[test]
fn a_close_refused_by_the_gate_keeps_the_client_attached() {
    let refused = ServerMsg::Error {
        message: "thread side has workers".to_string(),
    };
    assert_eq!(close_with(refused), Some(ThreadRef::parse("side").unwrap()));
}

#[test]
fn a_signal_at_the_question_sends_no_consent() {
    assert_eq!(close::close_consent(Some("y"), true), None);
    assert_eq!(close::close_consent(None, false), None);
    assert_eq!(close::close_consent(Some("y"), false), Some(Consent::Yes));
    assert_eq!(close::close_consent(Some("n"), false), Some(Consent::No));
    assert_eq!(close::close_consent(Some(""), false), Some(Consent::No));
}

#[test]
fn a_lost_settle_reply_never_resends_the_line() {
    let (session, _server) = pair_session(Duration::from_secs(5));
    session.end_session();
    let name = ThreadId::parse("side").unwrap();
    let error = session
        .send_settle(&name, close_id(), Consent::Yes)
        .unwrap_err();
    let loss = *error.downcast_ref::<Loss>().unwrap();
    assert_eq!(
        after_reconnect(loss, Reattach::Restored),
        AfterReconnect::NotResent
    );
}

#[test]
fn ctrl_d_still_only_detaches() {
    assert_eq!(
        prompt_step(Signal::CtrlD, false),
        PromptStep::Exit(Departure::UserQuit)
    );
}

#[test]
fn read_prompt_until_detaches_on_a_read_error_after_hangup() {
    let mut calls = 0;
    let hung_up = std::cell::Cell::new(false);
    let stopped = read_prompt_until(
        || {
            calls += 1;
            hung_up.set(true);
            Err::<(), _>(io::Error::from(io::ErrorKind::UnexpectedEof))
        },
        || hung_up.get(),
    );
    assert!(matches!(stopped, Ok(None)), "{stopped:?}");
    assert_eq!(calls, 1);
}

#[test]
fn read_prompt_until_keeps_a_read_error_without_hangup() {
    let error = read_prompt_until(
        || Err::<(), _>(io::Error::from(io::ErrorKind::UnexpectedEof)),
        || false,
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
}

#[test]
fn a_fallback_to_main_survives_a_retried_reconnect() {
    let mut fell_back = false;
    across_attempts(&mut fell_back, Reattach::FellBackToMain);
    assert_eq!(
        across_attempts(&mut fell_back, Reattach::Restored),
        Reattach::FellBackToMain
    );
}

fn refuse(message: &str) -> ServerMsg {
    ServerMsg::Error {
        message: message.into(),
    }
}

fn on_side_with_replies(replies: [ServerMsg; 3]) -> (RemoteSession, UnixStream) {
    let (session, mut server) = pair_session(Duration::from_millis(20));
    *session.attached.borrow_mut() = ThreadRef::parse("side").ok();
    for (id, reply) in replies.iter().enumerate() {
        let frame = encode_frame(id as u64, reply);
        server.write_all(frame.as_bytes()).unwrap();
    }
    (session, server)
}

fn attached_to_main() -> ServerMsg {
    ServerMsg::Done {
        message: "attached to main".into(),
    }
}

#[test]
fn a_refused_switch_falls_back_to_main_without_status() {
    let gone = || refuse("no thread side");
    let (session, server) = on_side_with_replies([gone(), gone(), attached_to_main()]);
    let reattach = session.reattach(|| false).unwrap();
    assert_eq!(reattach, Some(Reattach::FellBackToMain));
    assert_eq!(*session.attached.borrow(), None);
    let sent: Vec<ClientMsg> = BufReader::new(server)
        .lines()
        .take(2)
        .map(|line| decode_frame(&line.unwrap()).unwrap().body)
        .collect();
    let name = ThreadRef::parse("side").unwrap();
    assert_eq!(
        sent,
        [
            ClientMsg::Thread(ThreadCmd::Switch { name }),
            ClientMsg::Thread(ThreadCmd::Main),
        ]
    );
}

#[test]
fn a_switch_refused_while_serve_shuts_down_keeps_the_thread() {
    let down = || refuse(SHUTTING_DOWN);
    let (session, _server) = on_side_with_replies([down(), down(), attached_to_main()]);
    let reattach = session.reattach(|| false);
    assert_eq!(
        *session.attached.borrow(),
        ThreadRef::parse("side").ok(),
        "{reattach:?}"
    );
    let error = reattach.unwrap_err();
    assert_eq!(error.downcast_ref::<Loss>(), Some(&Loss::Unsent));
}

pub(super) fn refused_hello() -> Box<dyn Error> {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("serve.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let serve = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let frame = encode_frame(1, &refuse(SHUTTING_DOWN));
        stream.write_all(frame.as_bytes()).unwrap();
        stream
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let greeted = greet(&at(&socket), || Instant::now() >= deadline);
    drop(serve.join().unwrap());
    greeted.err().unwrap()
}

#[test]
fn a_hello_refused_while_serve_shuts_down_is_retried() {
    let error = refused_hello();
    assert_eq!(error.to_string(), SHUTTING_DOWN);
    assert_eq!(
        error_kind(&*error).map(|kind| dial_step(kind, 0)),
        Some(DialStep::Retry(DIAL_FIRST_DELAY))
    );
}

mod catalog;

mod worker;

mod chat_tools;
mod cross_host;
mod dial;
