use super::*;
use ralph_core::chat_thread::{AutoMode, ThreadId};
use ralph_core::chat_thread_auto::thread_closed_report;
use ralph_core::inbox_history::Fate;
use ralph_core::inbox_tool::{dismissal, parse_inbox_args, Dismissal, InboxCall};

struct DropAllConnection {
    stream: UnixStream,
    replies: BufReader<UnixStream>,
}

impl DropAllConnection {
    fn begin(fixture: &Fixture) -> (Self, Value) {
        let stream = UnixStream::connect(&fixture.socket).expect("connect");
        stream.set_read_timeout(Some(DEADLINE)).expect("timeout");
        let replies = BufReader::new(stream.try_clone().expect("stream"));
        let mut connection = Self { stream, replies };
        connection.send(1, json!({"type": "hello", "proto": VERSION}));
        assert_eq!(connection.receive(1)["type"], "hello");
        connection.send(2, inbox("/inbox drop --all"));
        let asked = connection.receive(2);
        (connection, asked)
    }

    fn start(fixture: &Fixture, prompt: &str) -> Self {
        let (connection, asked) = Self::begin(fixture);
        assert_eq!(
            asked,
            json!({"type": "ask", "ask": {"kind": "line", "prompt": prompt}})
        );
        connection
    }

    fn send(&self, id: u64, body: Value) {
        let frame = json!({"v": VERSION, "id": id, "body": body});
        writeln!(&self.stream, "{frame}").expect("write frame");
    }

    fn receive(&mut self, id: u64) -> Value {
        let deadline = Instant::now() + DEADLINE;
        loop {
            assert!(Instant::now() < deadline, "request {id} did not finish");
            let mut line = String::new();
            assert!(self.replies.read_line(&mut line).expect("frame") > 0);
            let frame: Value = serde_json::from_str(&line).expect("frame JSON");
            let kind = frame["body"]["type"].as_str();
            if frame["id"] == id && !matches!(kind, Some("notice" | "report" | "turn")) {
                return frame["body"].clone();
            }
        }
    }

    fn answer(&mut self, answer: Option<&str>) -> Value {
        self.send(2, json!({"type": "reply", "answer": {"line": answer}}));
        self.receive(2)
    }
}

fn drop_all_inbox(fixture: &Fixture) -> Inbox {
    Inbox::new(fixture.store().join(INBOX_DIR))
}

fn drop_all_post(inbox: &Inbox, worker: &str, status: &str) {
    let report: Report = serde_json::from_value(json!({
        "worker": worker, "at": "2026-01-01T00:00:00Z", "status": status, "text": worker
    }))
    .expect("report");
    inbox.post(&report, 1).expect("post");
    inbox.ledger().expect("ingest in posting order");
}

fn drop_all_reports() -> Fixture {
    let fixture = Fixture::start();
    let inbox = drop_all_inbox(&fixture);
    drop_all_post(&inbox, "w1", "done");
    drop_all_post(&inbox, "w2", "done");
    fixture
}

#[test]
fn drop_all_empty_does_not_ask() {
    let fixture = Fixture::start();
    assert_eq!(
        fixture.frame(inbox("/inbox drop --all")),
        shows("No reports to drop.")
    );
    assert_eq!(fixture.read("turns.log"), "");
}

#[test]
fn drop_all_asks_once_and_yes_includes_questions_and_blocked() {
    let fixture = Fixture::start();
    let inbox = drop_all_inbox(&fixture);
    for (worker, status) in [("w1", "done"), ("w2", "question"), ("w3", "blocked")] {
        drop_all_post(&inbox, worker, status);
    }
    let mut connection = DropAllConnection::start(
        &fixture,
        "Drop 3 reports? 2 are questions or blocked workers. [y/n]",
    );
    assert_eq!(inbox.unread_count().expect("unread"), 3);
    assert_eq!(connection.answer(Some("y")), shows("Dropped 3 reports."));
    assert_eq!(inbox.unread_count().expect("unread"), 0);
    let (_, retired) = inbox.with_history().expect("history");
    assert_eq!(retired.len(), 3);
    assert!(retired.iter().all(|entry| entry.fate == Fate::Dropped));
    assert_eq!(fixture.read("turns.log"), "");
}

#[test]
fn drop_all_singular_omits_attention_sentence() {
    let fixture = Fixture::start();
    drop_all_post(&drop_all_inbox(&fixture), "w1", "done");
    let mut connection = DropAllConnection::start(&fixture, "Drop 1 report? [y/n]");
    assert_eq!(connection.answer(Some("y")), shows("Dropped 1 report."));
    assert_eq!(fixture.read("turns.log"), "");
}

#[test]
fn drop_all_keeps_reports_awaiting_merge_or_drop() {
    let fixture = drop_all_reports();
    let inbox = drop_all_inbox(&fixture);
    let closed = thread_closed_report(
        &ThreadId::parse("side").expect("thread"),
        AutoMode::Merge,
        chrono::DateTime::UNIX_EPOCH,
    );
    inbox.post(&closed, 1).expect("closed report");
    inbox.ledger().expect("ingest close");
    let mut connection = DropAllConnection::start(&fixture, "Drop 2 reports? [y/n]");
    assert_eq!(
        connection.answer(Some("y")),
        shows("Dropped 2 reports. Kept 1 report awaiting a merge or drop decision.")
    );
    assert_eq!(inbox.peek().expect("unread"), [closed]);
    assert_eq!(fixture.read("turns.log"), "");
}

#[test]
fn drop_all_yes_preserves_late_arrivals() {
    let fixture = drop_all_reports();
    let inbox = drop_all_inbox(&fixture);
    let mut connection = DropAllConnection::start(&fixture, "Drop 2 reports? [y/n]");
    drop_all_post(&inbox, "w3", "done");
    assert_eq!(connection.answer(Some("y")), shows("Dropped 2 reports."));
    let unread = inbox.peek().expect("unread");
    assert_eq!(unread.len(), 1);
    assert_eq!(unread[0].from.to_string(), "w3");
    assert_eq!(fixture.read("turns.log"), "");
}

#[test]
fn drop_all_no_leaves_reports() {
    let fixture = drop_all_reports();
    let inbox = drop_all_inbox(&fixture);
    let before = inbox.peek().expect("unread");
    let mut connection = DropAllConnection::start(&fixture, "Drop 2 reports? [y/n]");
    let result = connection.answer(Some("n"));
    assert_eq!(result["type"], "screen", "{result}");
    assert!(
        result["text"]
            .as_str()
            .unwrap_or_default()
            .contains("cancelled"),
        "{result}"
    );
    assert_eq!(inbox.peek().expect("unread"), before);
    assert!(inbox.with_history().expect("history").1.is_empty());
    assert_eq!(fixture.read("turns.log"), "");
}

#[test]
fn drop_all_closed_input_leaves_reports() {
    let fixture = drop_all_reports();
    let inbox = drop_all_inbox(&fixture);
    let before = inbox.peek().expect("unread");
    let mut connection = DropAllConnection::start(&fixture, "Drop 2 reports? [y/n]");
    let result = connection.answer(None);
    assert_eq!(result["type"], "screen", "{result}");
    assert!(
        result["text"]
            .as_str()
            .unwrap_or_default()
            .contains("cancelled"),
        "{result}"
    );
    assert_eq!(inbox.peek().expect("unread"), before);
    assert_eq!(fixture.read("turns.log"), "");
}

#[test]
fn drop_all_warns_and_list_all_retains_newest_fifty() {
    let fixture = Fixture::start();
    let inbox = drop_all_inbox(&fixture);
    for n in 0..51 {
        drop_all_post(&inbox, &format!("worker-{n:02}"), "done");
    }
    let (mut connection, asked) = DropAllConnection::begin(&fixture);
    assert_eq!(asked["type"], "ask", "{asked}");
    assert_eq!(asked["ask"]["kind"], "line", "{asked}");
    let prompt = asked["ask"]["prompt"].as_str().unwrap_or_default();
    for text in [
        "Drop 51 reports?",
        "[y/n]",
        "Only the last 50 will appear in /inbox list --all.",
    ] {
        assert!(prompt.contains(text), "{asked}");
    }
    assert_eq!(connection.answer(Some("y")), shows("Dropped 51 reports."));
    assert_eq!(inbox.unread_count().expect("unread"), 0);
    let listed = fixture.frame(typed(None, "/inbox list --all"));
    let text = listed["text"].as_str().unwrap_or_default();
    assert!(!text.contains("worker-00"), "{listed}");
    for n in 1..51 {
        assert!(text.contains(&format!("worker-{n:02}")), "{listed}");
    }
    assert_eq!(fixture.read("turns.log"), "");
}

#[test]
fn drop_all_does_not_expand_mcp_dismissal_or_change_drop_n() {
    let fixture = Fixture::start();
    let inbox = drop_all_inbox(&fixture);
    drop_all_post(&inbox, "w1", "question");
    drop_all_post(&inbox, "w2", "blocked");
    assert!(parse_inbox_args(&json!({"id": "--all", "dismiss": "stale"})).is_err());
    let ledger = inbox.ledger().expect("ledger");
    for entry in ledger.entries() {
        let args = json!({"id": entry.id.to_string(), "dismiss": "stale"});
        assert!(matches!(
            parse_inbox_args(&args),
            Ok(InboxCall::Dismiss(_, _))
        ));
        assert!(matches!(
            dismissal(ledger.entries(), entry.id),
            Dismissal::NeedsPerson(_, _)
        ));
    }
    drop_all_post(&inbox, "w3", "done");
    let dropped = fixture.frame(typed(None, "/inbox drop 3"));
    assert_eq!(dropped["type"], "screen", "{dropped}");
    assert_eq!(inbox.unread_count().expect("unread"), 2);
    let mut connection = DropAllConnection::start(
        &fixture,
        "Drop 2 reports? 2 are questions or blocked workers. [y/n]",
    );
    assert_eq!(connection.answer(Some("y")), shows("Dropped 2 reports."));
    assert_eq!(inbox.unread_count().expect("unread"), 0);
    assert_eq!(fixture.read("turns.log"), "");
}

fn drop_all_ui_question(root: &Path, pty: &Pty) -> String {
    pty.keys()
        .write_all(b"/inbox drop --all\r")
        .expect("command");
    let screen = wait_until("drop all question or usage", root, || {
        let bytes = pty.output.lock().expect("output").clone();
        let screen = vt::screen_text(&bytes);
        (screen.contains("Drop 2 reports?") || screen.contains("Usage: /inbox")).then_some(screen)
    });
    assert!(screen.contains("Drop 2 reports? [y/n]"), "{screen}");
    screen
}

#[test]
fn drop_all_ctrl_c_leaves_reports_over_connect() {
    let fixture = drop_all_reports();
    let (_child, pty) = fixture.attach();
    drop_all_ui_question(fixture.root(), &pty);
    pty.keys().write_all(b"\x03").expect("interrupt");
    fixture.shows(&pty, "cancelled");
    assert_eq!(drop_all_inbox(&fixture).unread_count().expect("unread"), 2);
    assert_eq!(fixture.read("turns.log"), "");
}

#[test]
fn drop_all_yes_in_prompt_pane() {
    let fixture = drop_all_reports();
    let (_child, pty) = fixture.prompt_pane(&[]);
    drop_all_ui_question(fixture.root(), &pty);
    pty.keys().write_all(b"y\r").expect("answer");
    fixture.shows(&pty, "Dropped 2 reports.");
    assert_eq!(drop_all_inbox(&fixture).unread_count().expect("unread"), 0);
    assert_eq!(fixture.read("turns.log"), "");
}

#[test]
fn drop_all_yes_in_local_chat() {
    let dir = tempfile::tempdir().expect("temp dir");
    Fixture::prepare(dir.path(), "");
    let store = dir.path().join("store");
    let inbox = Inbox::new(store.join(INBOX_DIR));
    drop_all_post(&inbox, "w1", "done");
    drop_all_post(&inbox, "w2", "done");
    let pty = Pty::open();
    let mut chat = command(dir.path(), &["chat", "--store", &store.to_string_lossy()]);
    pty.attach(&mut chat);
    let _child = Reaped(chat.spawn().expect("chat"));
    wait_until("local prompt", dir.path(), || pty.prompts().then_some(()));
    drop_all_ui_question(dir.path(), &pty);
    pty.keys().write_all(b"y\r").expect("answer");
    wait_until("local drop result", dir.path(), || {
        let bytes = pty.output.lock().expect("output").clone();
        vt::screen_text(&bytes)
            .contains("Dropped 2 reports.")
            .then_some(())
    });
    assert_eq!(inbox.unread_count().expect("unread"), 0);
    assert_eq!(read(dir.path(), "turns.log"), "");
}
