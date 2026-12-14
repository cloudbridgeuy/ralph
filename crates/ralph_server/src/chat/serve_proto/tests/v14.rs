use super::super::{
    catch_up, decode_frame, encode_frame, hello_reply_with_identity, push_inbox_event,
    worker_blocked_pushes, CaughtUp, ClientMsg, Covered, EventSeq, HeardBlockedMap, PingToken,
    PushEvent, ReplayOutcome, ServeId, ServerMsg, Standing, StandingAsk, StandingBlock,
    WorkerBlockedMap, VERSION,
};
use ralph_core::chat_answer::AnswerTarget;
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_thread::{ThreadId, ThreadLabel};
use ralph_core::worker::{BlockedContent, Report as InboxReport, ReportStatus, WorkerId};
use std::collections::BTreeMap;

fn content(request_id: &str, tool: &str) -> BlockedContent {
    BlockedContent {
        request_id: request_id.into(),
        tool: tool.into(),
        summary: "ls".into(),
        options: Vec::new(),
        pending: Vec::new(),
    }
}

#[test]
fn v14_hello_heartbeat_ping_pong_replay_push_and_chat_ask_round_trip() {
    let serve_id = ServeId::new(7, 0xdead_beef_cafe_babe);
    for msg in [
        ClientMsg::Ping {
            token: PingToken(42),
        },
        ClientMsg::Replay {
            serve_id,
            after: EventSeq(9),
        },
    ] {
        let decoded = decode_frame::<ClientMsg>(encode_frame(3, &msg).trim_end()).unwrap();
        assert_eq!((decoded.v, decoded.id, decoded.body), (VERSION, 3, msg));
    }

    let worker = WorkerId::parse("w1").unwrap();
    let label = ThreadLabel::parse("Auth work").unwrap();
    let thread = ThreadId::parse("t4").unwrap();
    let frames = [
        hello_reply_with_identity(VERSION, None, serve_id, EventSeq(12)),
        ServerMsg::Heartbeat { seq: EventSeq(12) },
        ServerMsg::Pong {
            token: PingToken(42),
        },
        ServerMsg::Push {
            seq: EventSeq(1),
            event: PushEvent::Alert {
                thread: Some(label.clone()),
                notice: "blocked".into(),
            },
        },
        ServerMsg::Push {
            seq: EventSeq(2),
            event: PushEvent::Blocked {
                thread: Some(thread.clone()),
                label: Some(label.clone()),
                worker,
                content: Some(content("r1", "Bash")),
            },
        },
        ServerMsg::ReplayEnd {
            head_seq: EventSeq(12),
            outcome: ReplayOutcome::Truncated,
        },
        ServerMsg::ChatAsk {
            thread: Some(thread),
            label: Some(label),
            content: content("c1", "mcp__mcptools__execute"),
        },
    ];
    for msg in frames {
        let back = decode_frame::<ServerMsg>(encode_frame(5, &msg).trim_end()).unwrap();
        assert_eq!(
            serde_json::to_value(&back.body).unwrap(),
            serde_json::to_value(&msg).unwrap()
        );
    }
}

#[test]
fn push_inbox_event_and_worker_blocked_pushes_use_typed_fields() {
    let w1 = WorkerId::parse("w1").unwrap();
    let report = InboxReport::from_worker(
        &w1,
        chrono::DateTime::UNIX_EPOCH,
        ReportStatus::Done,
        "done".into(),
    );
    assert!(matches!(
        push_inbox_event(&SessionKey::Main, report, 2),
        PushEvent::Inbox {
            thread: None,
            unread: 2,
            ..
        }
    ));

    let mut now = WorkerBlockedMap::new();
    now.insert((None, w1.clone()), content("r1", "Bash"));
    let raised = worker_blocked_pushes(&WorkerBlockedMap::new(), &now, &ThreadLabel::of);
    assert_eq!(
        raised,
        vec![PushEvent::Blocked {
            thread: None,
            label: None,
            worker: w1.clone(),
            content: Some(content("r1", "Bash")),
        }]
    );

    let standing = Standing {
        covered: vec![Covered {
            thread: None,
            label: None,
        }],
        blocked: vec![StandingBlock {
            thread: None,
            worker: w1.clone(),
            content: content("r1", "Bash"),
        }],
        asks: vec![StandingAsk {
            thread: None,
            content: content("a1", "tool"),
        }],
    };
    let heard: HeardBlockedMap =
        BTreeMap::from([((None, AnswerTarget::Worker(w1)), content("r1", "Bash"))]);
    assert_eq!(
        catch_up(&heard, &standing),
        vec![CaughtUp::ChatAsk {
            thread: None,
            label: None,
            content: content("a1", "tool")
        }]
    );
}

fn thread_id(thread: Option<&str>) -> Option<ThreadId> {
    thread.map(|s| ThreadId::parse(s).unwrap())
}

fn heard_key(thread: Option<&str>, target: AnswerTarget) -> (Option<ThreadId>, AnswerTarget) {
    (thread_id(thread), target)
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

fn caught_blocked(thread: Option<&str>, worker: &str, content: Option<BlockedContent>) -> CaughtUp {
    CaughtUp::Blocked {
        thread: thread_id(thread),
        label: thread.map(|s| ThreadLabel::parse(s).unwrap()),
        worker: WorkerId::parse(worker).unwrap(),
        content,
    }
}

fn caught_ask(thread: Option<&str>, content: BlockedContent) -> CaughtUp {
    CaughtUp::ChatAsk {
        thread: thread_id(thread),
        label: thread.map(|s| ThreadLabel::parse(s).unwrap()),
        content,
    }
}

#[test]
fn a_block_raised_while_away_is_reported() {
    let raised = content("r1", "Bash");
    let held = content("r2", "tool");
    let now = standing(
        &[None, Some("side")],
        &[(None, "w1", raised.clone())],
        &[(Some("side"), held.clone())],
    );
    assert_eq!(
        catch_up(&HeardBlockedMap::new(), &now),
        vec![
            caught_blocked(None, "w1", Some(raised)),
            caught_ask(Some("side"), held),
        ]
    );
}

#[test]
fn a_changed_request_is_reported_again() {
    let heard = HeardBlockedMap::from([
        (
            heard_key(None, AnswerTarget::Worker(WorkerId::parse("w1").unwrap())),
            content("r1", "Bash"),
        ),
        (heard_key(None, AnswerTarget::Chat), content("r2", "tool")),
    ]);
    let worker = content("r3", "Bash");
    let ask = content("r4", "tool");
    let now = standing(
        &[None],
        &[(None, "w1", worker.clone())],
        &[(None, ask.clone())],
    );
    assert_eq!(
        catch_up(&heard, &now),
        vec![
            caught_blocked(None, "w1", Some(worker)),
            caught_ask(None, ask),
        ]
    );
}

#[test]
fn a_worker_block_settled_while_away_is_reported() {
    let heard = HeardBlockedMap::from([(
        heard_key(
            Some("side"),
            AnswerTarget::Worker(WorkerId::parse("w1").unwrap()),
        ),
        content("r1", "Bash"),
    )]);
    assert_eq!(
        catch_up(&heard, &standing(&[Some("side")], &[], &[])),
        vec![caught_blocked(Some("side"), "w1", None)]
    );
}

#[test]
fn a_block_already_heard_is_not_repeated() {
    let worker = content("r1", "Bash");
    let ask = content("r2", "tool");
    let heard = HeardBlockedMap::from([
        (
            heard_key(None, AnswerTarget::Worker(WorkerId::parse("w1").unwrap())),
            worker.clone(),
        ),
        (heard_key(None, AnswerTarget::Chat), ask.clone()),
    ]);
    let now = standing(&[None], &[(None, "w1", worker)], &[(None, ask)]);
    assert!(catch_up(&heard, &now).is_empty());
}

#[test]
fn an_uncovered_session_is_never_reported_settled() {
    let heard = HeardBlockedMap::from([(
        heard_key(
            Some("side"),
            AnswerTarget::Worker(WorkerId::parse("w1").unwrap()),
        ),
        content("r1", "Bash"),
    )]);
    assert!(catch_up(&heard, &standing(&[None], &[], &[])).is_empty());
}

#[test]
fn a_gone_chat_ask_is_dropped_without_a_line() {
    let heard =
        HeardBlockedMap::from([(heard_key(None, AnswerTarget::Chat), content("r1", "tool"))]);
    assert!(catch_up(&heard, &standing(&[None], &[], &[])).is_empty());
}
