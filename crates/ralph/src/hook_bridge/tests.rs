use super::*;
use ralph_core::worker::{HookEvent, McpCall, WorkerEvent, ALLOW_ONCE};
use ralph_server::hook_bridge::{deliver, HookQueue, HookReply, HookSocket};
use ralph_server::permission_queue::PermissionQueue;
use ralph_server::worker_events::Events;
use ralph_server::worker_mcp::Inbox;
use std::fs;
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt;
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

struct Served {
    dir: tempfile::TempDir,
    socket: HookSocket,
    queue: Arc<HookQueue>,
    events: Events,
}

fn served(scheduled: bool) -> Served {
    let dir = tempfile::tempdir().unwrap();
    let socket = HookSocket::bind(&dir.path().join("hook.sock")).unwrap();
    let events = Events::default();
    let inbox = Inbox::new(dir.path().join("inbox"));
    let queue = Arc::new(PermissionQueue::new(
        "p".into(),
        "w".into(),
        inbox,
        Arc::clone(&events),
    ));
    socket.serve(Arc::clone(&queue), scheduled).unwrap();
    Served {
        dir,
        socket,
        queue,
        events,
    }
}

fn ask(tool_use_id: &str) -> BridgeAsk {
    shell_ask(tool_use_id, "echo hi")
}

fn shell_ask(tool_use_id: &str, command: &str) -> BridgeAsk {
    BridgeAsk {
        tool_use_id: tool_use_id.to_string(),
        command: command.to_string(),
        mcp: None,
        pre_tool: None,
    }
}

fn mcp_ask(server: &str, tool: &str) -> BridgeAsk {
    BridgeAsk {
        tool_use_id: "t1".to_string(),
        command: String::new(),
        mcp: Some(McpCall {
            server: server.to_string(),
            tool: tool.to_string(),
        }),
        pre_tool: None,
    }
}

fn next_event(events: &Events, wanted: fn(&WorkerEvent) -> bool) -> WorkerEvent {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let found = {
            let mut events = events.lock().unwrap();
            let at = events.iter().position(wanted);
            at.map(|at| events.remove(at))
        };
        if let Some(event) = found {
            return event;
        }
        assert!(Instant::now() < deadline, "no event in time");
        thread::sleep(Duration::from_millis(20));
    }
}

fn asked(events: &Events) -> String {
    match next_event(events, |e| matches!(e, WorkerEvent::PermissionAsked(_))) {
        WorkerEvent::PermissionAsked(content) => content.request_id,
        other => panic!("{other:?}"),
    }
}

fn answer(served: &Served, request_id: &str) -> Result<(), String> {
    let (reply, option) = served.queue.take_answer(request_id, ALLOW_ONCE)?;
    deliver(reply, option.option_id, request_id)
}

#[test]
fn the_chosen_option_reaches_the_hook() {
    let served = served(false);
    for (tool_use_id, request_id) in [("t1", "p.t1"), ("", "p.hook-1")] {
        let path = served.socket.path().to_path_buf();
        let hook = thread::spawn(move || ask_bridge(&path, &ask(tool_use_id)));
        assert_eq!(asked(&served.events), request_id);
        answer(&served, request_id).unwrap();
        assert_eq!(
            hook.join().unwrap(),
            HookOutcome::Answered(ALLOW_ONCE.to_string())
        );
    }
}

#[test]
fn a_hook_that_leaves_settles_its_request_and_a_late_answer_is_stale() {
    let served = served(false);
    let mut hook = UnixStream::connect(served.socket.path()).unwrap();
    hook.write_all(encode_line(&ask("t1")).as_bytes()).unwrap();
    assert_eq!(asked(&served.events), "p.t1");
    drop(hook);
    next_event(&served.events, |e| {
        matches!(e, WorkerEvent::PermissionSettled)
    });
    let late = answer(&served, "p.t1").unwrap_err();
    assert!(late.contains("stale request p.t1"), "{late}");
}

#[test]
fn an_answer_after_the_hook_gave_up_is_refused() {
    let (answer, chosen) = mpsc::channel();
    drop(chosen);
    let reply = HookReply {
        id: "t1".to_string(),
        answer,
    };
    let refused = deliver(reply, ALLOW_ONCE.to_string(), "p.t1").unwrap_err();
    assert!(refused.contains("stale request p.t1"), "{refused}");
}

#[test]
fn the_socket_is_private_and_removed_on_drop() {
    let Served { dir, socket, .. } = served(false);
    let path = socket.path().to_path_buf();
    let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    drop(socket);
    assert!(!path.exists());
    assert!(matches!(
        ask_bridge(&dir.path().join("hook.sock"), &ask("t1")),
        HookOutcome::BridgeGone(_)
    ));
}

fn scheduled_reply(served: &Served, ask: &BridgeAsk) -> String {
    let mut hook = UnixStream::connect(served.socket.path()).unwrap();
    hook.write_all(encode_line(ask).as_bytes()).unwrap();
    hook.shutdown(Shutdown::Write).unwrap();
    let mut reply = String::new();
    hook.read_to_string(&mut reply).unwrap();
    reply
}

fn inbox_reports(served: &Served) -> usize {
    fs::read_dir(served.dir.path().join("inbox")).map_or(0, Iterator::count)
}

#[test]
fn a_scheduled_hook_allows_an_ordinary_command_without_asking() {
    let served = served(true);
    let reply = scheduled_reply(&served, &ask("t1"));
    assert!(
        reply.contains(r#""answer":"chosen","option_id":"allow_once""#),
        "{reply}"
    );
    assert!(served.events.lock().unwrap().is_empty());
    assert_eq!(inbox_reports(&served), 0);
}

#[test]
fn a_scheduled_push_is_denied_and_reported_without_asking() {
    let served = served(true);
    let reply = scheduled_reply(&served, &shell_ask("t1", "git push origin HEAD"));
    assert!(
        reply.contains(r#""answer":"refused_unattended""#),
        "{reply}"
    );
    assert!(served.events.lock().unwrap().is_empty());
    assert_eq!(inbox_reports(&served), 1);
}

#[test]
fn a_scheduled_mcptools_execute_is_denied_and_reported() {
    let served = served(true);
    let reply = scheduled_reply(&served, &mcp_ask("mcptools", "execute"));
    assert!(
        reply.contains(r#""answer":"refused_unattended""#),
        "{reply}"
    );
    assert_eq!(inbox_reports(&served), 1);
}

#[test]
fn a_scheduled_report_call_is_allowed() {
    let served = served(true);
    let reply = scheduled_reply(&served, &mcp_ask("ralph-worker", "report"));
    assert!(reply.contains(r#""option_id":"allow_once""#), "{reply}");
    assert_eq!(inbox_reports(&served), 0);
}

#[test]
fn a_scheduled_hook_deny_says_the_worker_runs_unattended() {
    let served = served(true);
    let shown = hook_output(
        &ask_bridge(served.socket.path(), &shell_ask("t1", "gh pr create")),
        Some(HookEvent::BeforeShellExecution),
    );
    assert!(shown.contains("this worker runs unattended"), "{shown}");
    assert!(!shown.contains("the person"), "{shown}");
}

fn pre_tool_ask(tool: &str, path: &str) -> BridgeAsk {
    let stdin = format!(
        r#"{{"hook_event_name":"preToolUse","tool_name":"{tool}","tool_input":{{"file_path":"{path}"}},"tool_use_id":"t1","workspace_roots":["/r/w"]}}"#
    );
    bridge_ask(parse_hook_input(&stdin).unwrap())
}

#[test]
fn a_scheduled_outside_file_write_is_denied_and_reported() {
    for (tool, path) in [
        ("Write", "/etc/hosts"),
        ("Delete", "../x"),
        ("Write", ".cursor/hooks.json"),
    ] {
        let served = served(true);
        let reply = scheduled_reply(&served, &pre_tool_ask(tool, path));
        assert!(
            reply.contains(r#""answer":"refused_unattended""#),
            "{tool} {path}: {reply}"
        );
        assert!(served.events.lock().unwrap().is_empty());
        assert_eq!(inbox_reports(&served), 1, "{tool} {path}");
    }
}

#[test]
fn a_scheduled_inside_write_or_outside_read_is_allowed_without_a_report() {
    for (tool, path) in [("Write", "src/a.rs"), ("Read", "/etc/hosts")] {
        let served = served(true);
        let reply = scheduled_reply(&served, &pre_tool_ask(tool, path));
        assert!(reply.contains(r#""option_id":"allow_once""#), "{reply}");
        assert_eq!(inbox_reports(&served), 0, "{tool} {path}");
    }
}
