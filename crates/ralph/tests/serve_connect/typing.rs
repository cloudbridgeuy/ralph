use super::editing::SETTLE;
use super::hold::sigint;
use super::*;
use ralph_core::schedule::Task;
use ralph_server::schedule_store::ScheduleStore;
use std::io::ErrorKind;
use std::net::Shutdown;
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Weak;
use std::thread::JoinHandle;

#[path = "verify.rs"]
mod verify;

const ALLOW: &str = "Allow? [y]es once";
const CELL: &str = "!!touch ../began; until [ -e ../go ]; do sleep 0.05; done";
const WAITING: &str = "A question is waiting. It shows when you leave this line.";
const PIPE_POLL: Duration = Duration::from_millis(50);

struct Link {
    client: Option<UnixStream>,
    upstream: UnixStream,
    stop: Arc<AtomicBool>,
    pumps: Vec<JoinHandle<()>>,
}

impl Link {
    fn close(&mut self) {
        let Some(client) = self.client.take() else {
            return;
        };
        self.stop.store(true, Ordering::Release);
        let _ = client.shutdown(Shutdown::Both);
        drop(client);
        let _ = self.upstream.shutdown(Shutdown::Both);
        for pump in self.pumps.drain(..) {
            let _ = pump.join();
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.close();
    }
}

#[derive(Default)]
pub(super) struct Links {
    open: Arc<Mutex<Vec<Link>>>,
    sent: Output,
}

impl Links {
    pub(super) fn cut(&self) {
        let links: Vec<_> = self.open.lock().expect("links").drain(..).collect();
        assert!(!links.is_empty(), "relay had no open link to cut");
        for mut link in links {
            link.close();
        }
    }
}

fn pipe(
    mut from: UnixStream,
    mut to: UnixStream,
    seen: Output,
    stop: Arc<AtomicBool>,
) -> JoinHandle<()> {
    from.set_read_timeout(Some(PIPE_POLL)).expect("timeout");
    std::thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        while !stop.load(Ordering::Acquire) {
            match from.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if to.write_all(&chunk[..n]).is_err() {
                        break;
                    }
                    seen.lock().expect("seen").extend_from_slice(&chunk[..n]);
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                    ) => {}
                Err(_) => break,
            }
        }
        if !stop.load(Ordering::Acquire) {
            let _ = to.shutdown(Shutdown::Both);
        }
    })
}

pub(super) fn link(from: &UnixStream, to: &UnixStream, seen: Output) {
    let _ = pipe(
        from.try_clone().expect("from"),
        to.try_clone().expect("to"),
        seen,
        Arc::new(AtomicBool::new(false)),
    );
}

pub(super) fn relay(listener: UnixListener, serve: PathBuf) -> Links {
    let links = Links::default();
    let open: Weak<Mutex<Vec<Link>>> = Arc::downgrade(&links.open);
    let sent = links.sent.clone();
    std::thread::spawn(move || {
        for client in listener.incoming().map_while(Result::ok) {
            let Some(open) = open.upgrade() else {
                break;
            };
            let upstream = UnixStream::connect(&serve).expect("serve");
            let stop = Arc::new(AtomicBool::new(false));
            let mut guard = open.lock().expect("links");
            let pumps = vec![
                pipe(
                    client.try_clone().expect("client"),
                    upstream.try_clone().expect("upstream"),
                    sent.clone(),
                    Arc::clone(&stop),
                ),
                pipe(
                    upstream.try_clone().expect("upstream"),
                    client.try_clone().expect("client"),
                    Output::default(),
                    Arc::clone(&stop),
                ),
            ];
            guard.push(Link {
                client: Some(client),
                upstream,
                stop,
                pumps,
            });
            drop(guard);
            drop(open);
        }
    });
    links
}

impl Fixture {
    pub(super) fn attach_by_relay(&mut self) -> (Reaped, Pty, Links) {
        let relayed = self.root().join("relay.sock");
        let listener = UnixListener::bind(&relayed).expect("relay");
        let serve = std::mem::replace(&mut self.socket, relayed);
        let links = relay(listener, serve.clone());
        let (child, pty) = self.attach();
        self.socket = serve;
        (child, pty, links)
    }

    pub(super) fn cut(&self, pty: &Pty, links: &Links) {
        links.cut();
        self.shows(pty, "reconnected");
    }

    fn asks(&self, pty: &Pty, question: &str) {
        self.wait_for("the question or its notice", |f| {
            let screen = f.screen(&pty.output);
            (screen.contains(question) || screen.contains(WAITING)).then_some(())
        });
        sleep(SETTLE * 2);
    }

    fn held_turn(&self, line: &str) -> (Reaped, Pty) {
        let (child, pty) = self.attach();
        self.press(&pty, &format!("{line}\r"));
        self.turns_hold(line);
        (child, pty)
    }

    pub(super) fn turns_hold(&self, text: &str) {
        self.wait_for(&format!("a turn with {text:?}"), |f| {
            f.read("turns.log").contains(text).then_some(())
        });
    }

    fn draft(&self, pty: &Pty, text: &str) {
        self.type_keys(pty, text);
        self.shows(pty, text);
        self.wait_for("the queue editor", |_| pty.prompts().then_some(()));
    }

    fn queue_line(&self, pty: &Pty, text: &str, marker: &str) {
        self.draft(pty, text);
        self.type_keys(pty, "\r");
        self.shows(pty, marker);
    }

    fn type_keys(&self, pty: &Pty, keys: &str) {
        pty.keys().write_all(keys.as_bytes()).expect("type keys");
    }

    pub(super) fn release(&self) {
        fs::write(self.root().join("release"), "").expect("release");
    }

    fn restart_serve(&mut self) {
        self.serve.0.kill().expect("kill serve");
        self.serve.0.wait().expect("reap serve");
        self.release();
        let store = self.store().to_string_lossy().into_owned();
        let mut serve = command(self.root(), &["serve", "--store", &store]);
        serve.stdout(Stdio::null()).stderr(Stdio::null());
        self.serve = Reaped(serve.spawn().expect("spawn serve"));
    }

    pub(super) fn turn_count(&self) -> usize {
        self.read("turns.log").lines().count()
    }

    fn deny(&self, pty: &Pty) {
        self.type_keys(pty, "n\r");
        self.wait_for("the answer", |f| {
            f.read("received.log").contains("deny").then_some(())
        });
    }

    fn line_is_at_the_prompt(&self, pty: &Pty) {
        self.press(pty, "-kept");
        assert!(!self.read("turns.log").contains("queued-zq"));
        self.enter(pty, "", REPLY);
        let turns = self.read("turns.log");
        assert!(turns.contains("queued-zq-kept"), "{turns}");
        assert_eq!(turns.matches("queued-zq").count(), 1, "{turns}");
    }
}

fn typed_before(command: &str) -> (Fixture, Reaped, Pty) {
    let mut fixture = Fixture::start_with("[chat]\neditor = [\"edit-plan\"]\n");
    let editor = "touch ../editing; read -r line; printf %s \"$line\" > ../edited";
    fixture.script("edit-plan", editor);
    fixture.plan("step");
    fixture.talk_in_a_thread();
    let (child, pty) = fixture.attach();
    if command == "/thread close" {
        fixture.enter(&pty, "/thread switch auth", "attached to");
    }
    fixture.press(&pty, "HOLDTURN\r");
    fixture.turns_hold("HOLDTURN");
    fixture.queue_line(&pty, CELL, "queued 1");
    fixture.queue_line(&pty, command, "queued 2");
    fixture.release();
    fixture.wait_for("the cell", |f| {
        f.root().join("began").exists().then_some(())
    });
    fixture.type_keys(&pty, "y\r");
    sleep(SETTLE);
    fs::write(fixture.root().join("go"), "").expect("end the cell");
    (fixture, child, pty)
}

#[test]
fn a_line_typed_during_a_turn_is_sent_once_when_it_ends() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN");
    fixture.queue_line(&pty, "queued-zq", "queued 1");
    assert_eq!(fixture.turn_count(), 1);
    fixture.release();
    fixture.turns_hold("queued-zq");
    fixture.press(&pty, "last-zq\r");
    fixture.turns_hold("last-zq");
    let turns = fixture.read("turns.log");
    assert_eq!(turns.matches("queued-zq").count(), 1, "{turns}");
    assert_eq!(fixture.turn_count(), 3, "{turns}");
}

#[test]
fn two_queued_lines_are_one_turn() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN");
    fixture.queue_line(&pty, "one-zq", "queued 1");
    fixture.queue_line(&pty, "two-zq", "queued 2");
    fixture.release();
    fixture.turns_hold("one-zq\\n\\ntwo-zq");
    assert_eq!(fixture.turn_count(), 2);
}

#[test]
fn a_queued_command_is_not_joined_into_a_turn() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN");
    fixture.queue_line(&pty, "one-zq", "queued 1");
    fixture.queue_line(&pty, "/nudge w1", "queued 2");
    fixture.release();
    fixture.shows(&pty, "/nudge w1 is not served over --connect");
    let turns = fixture.read("turns.log");
    assert!(!turns.contains("nudge"), "{turns}");
    assert_eq!(fixture.turn_count(), 2);
}

#[test]
fn ctrl_c_returns_the_queued_line_to_the_prompt() {
    let fixture = Fixture::start();
    let (child, pty) = fixture.held_turn("HOLDTURN");
    fixture.queue_line(&pty, "queued-zq", "queued 1");
    sigint(&child);
    fixture.press(&pty, "");
    fixture.release();
    fixture.line_is_at_the_prompt(&pty);
}

#[test]
fn a_connection_lost_during_the_turn_returns_the_queued_line() {
    let mut fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN");
    fixture.queue_line(&pty, "queued-zq", "queued 1");
    fixture.restart_serve();
    fixture.shows(&pty, "reply lost, not sent again");
    fixture.line_is_at_the_prompt(&pty);
    assert_eq!(fixture.turn_count(), 2);
}

#[test]
fn a_line_queued_for_a_thread_still_runs_once_after_a_switch() {
    let mut fixture = Fixture::start();
    fixture.talk_in_a_thread();
    let (_child, pty) = fixture.held_turn("HOLDTURN");
    fixture.queue_line(&pty, "/thread switch auth", "queued 1");
    fixture.queue_line(&pty, "queued-zq", "queued 2");
    fixture.release();
    fixture.shows(&pty, "attached to");
    fixture.turns_hold("queued-zq");
    sleep(SETTLE);
    assert_eq!(fixture.read("turns.log").matches("queued-zq").count(), 1);
    let queued = fixture.turn_process("queued-zq");
    assert_ne!(queued, fixture.turn_process("talk about auth"));
    assert_eq!(queued, fixture.turn_process("HOLDTURN"));
}

#[test]
fn a_message_queued_mid_turn_in_main_arrives_in_main_after_a_switch() {
    let mut fixture = Fixture::start();
    fixture.client(&[("/thread open elyx --new", "thread elyx is open")]);
    let (_child, pty) = fixture.held_turn("HOLDTURN");
    fixture.queue_line(&pty, "/thread switch elyx", "queued 1");
    fixture.queue_line(&pty, "main-zq", "queued 2");
    fixture.release();
    fixture.shows(&pty, "attached to");
    fixture.turns_hold("main-zq");
    sleep(SETTLE);
    assert_eq!(fixture.turn_count(), 2, "{}", fixture.read("turns.log"));
    assert_eq!(
        fixture.turn_process("main-zq"),
        fixture.turn_process("HOLDTURN")
    );
}

#[test]
fn queued_text_does_not_answer_a_permission_prompt() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN ASKTURN");
    fixture.queue_line(&pty, "y", "queued 1");
    fixture.draft(&pty, "draft-zq");
    fixture.release();
    fixture.shows(&pty, WAITING);
    fixture.type_keys(&pty, "\r");
    fixture.shows(&pty, "Allow? [y]es once");
    sleep(SETTLE);
    assert_eq!(fixture.read("received.log"), "");
    fixture.deny(&pty);
    fixture.turns_hold("y\\n\\ndraft-zq");
    assert_eq!(fixture.turn_count(), 2);
}

#[test]
fn a_question_waits_until_the_person_leaves_the_line() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN ASKTURN");
    fixture.draft(&pty, "use option ");
    fixture.release();
    fixture.shows(&pty, WAITING);
    sleep(SETTLE);
    assert!(!fixture.screen(&pty.output).contains("Allow?"));
    fixture.queue_line(&pty, "a", "queued 1");
    fixture.shows(&pty, "Allow? [y]es once");
    sleep(SETTLE);
    assert_eq!(fixture.read("received.log"), "");
    assert_eq!(fixture.turn_count(), 1);
    fixture.deny(&pty);
    fixture.turns_hold("use option a");
    let turns = fixture.read("turns.log");
    assert_eq!(turns.matches("use option a").count(), 1, "{turns}");
    assert_eq!(fixture.turn_count(), 2, "{turns}");
}

#[test]
fn ctrl_c_while_a_question_waits_cancels_the_turn_unasked() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN ASKTURN");
    fixture.queue_line(&pty, "queued-zq", "queued 1");
    fixture.draft(&pty, "draft-zq");
    fixture.release();
    fixture.shows(&pty, WAITING);
    fixture.type_keys(&pty, "\x03");
    fixture.press(&pty, "\x03");
    sleep(SETTLE);
    fixture.press(&pty, "-kept");
    fixture.shows(&pty, "queued-zq-kept");
    assert!(!fixture.screen(&pty.output).contains("Allow?"));
    assert!(!fixture.read("received.log").contains("allow"));
    assert_eq!(fixture.turn_count(), 1);
}

#[test]
fn a_connection_lost_while_a_question_waits_returns_the_line() {
    let mut fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN ASKTURN");
    fixture.draft(&pty, "queued-zq");
    fixture.release();
    fixture.shows(&pty, WAITING);
    fixture.restart_serve();
    fixture.type_keys(&pty, "\r");
    fixture.shows(&pty, "Allow? [y]es once");
    fixture.type_keys(&pty, "n\r");
    fixture.shows(&pty, "reply lost, not sent again");
    fixture.press(&pty, "-kept\r");
    fixture.turns_hold("queued-zq-kept");
    assert_eq!(fixture.turn_count(), 2);
}

#[test]
fn a_line_typed_across_a_reconnect_does_not_answer_a_question() {
    let mut fixture = Fixture::start();
    let (_child, pty, links) = fixture.attach_by_relay();
    fixture.press(&pty, "HOLDTURN ASKTURN\r");
    fixture.turns_hold("ASKTURN");
    fixture.draft(&pty, "use option ");
    fixture.cut(&pty, &links);
    fixture.type_keys(&pty, "a\r");
    sleep(SETTLE);
    fixture.release();
    fixture.asks(&pty, ALLOW);
    assert_eq!(fixture.read("received.log"), "");
    fixture.type_keys(&pty, "\r");
    fixture.shows(&pty, ALLOW);
    sleep(SETTLE);
    assert_eq!(fixture.read("received.log"), "");
    fixture.deny(&pty);
    fixture.press(&pty, "-kept");
    sleep(SETTLE);
    assert_eq!(fixture.turn_count(), 1);
    fixture.enter(&pty, "", REPLY);
    fixture.turns_hold("use option a");
    assert_eq!(fixture.turn_count(), 2);
}

#[test]
fn a_question_settled_while_the_line_is_open_is_not_answered_again() {
    let mut fixture = Fixture::start();
    let (_child, pty, links) = fixture.attach_by_relay();
    fixture.press(&pty, "HOLDTURN ASKTURN\r");
    fixture.turns_hold("ASKTURN");
    fixture.draft(&pty, "use option ");
    fixture.cut(&pty, &links);
    fixture.release();
    fixture.shows(&pty, WAITING);
    let standing = fixture.frame(json!({"type": "standing"})).to_string();
    let request = standing.split("\"request_id\":\"").nth(1);
    let request = request.and_then(|rest| rest.split('"').next());
    let deny = json!({
        "type": "answer", "thread": null, "worker": "@chat",
        "request": request.expect(&standing), "option": "deny"
    });
    assert_eq!(fixture.frame(deny)["type"], "done");
    fixture.press(&pty, "\r");
    fixture.shows(&pty, ALLOW);
    fixture.type_keys(&pty, "a\r");
    fixture.press(&pty, "-kept");
    let received = fixture.read("received.log");
    assert_eq!(received.lines().count(), 1, "{received}");
    assert!(received.contains("deny"), "{received}");
    assert_eq!(fixture.turn_count(), 1);
}

#[test]
fn a_watched_question_shows_at_once_when_nothing_is_typed() {
    let mut fixture = Fixture::start();
    let (_child, pty, links) = fixture.attach_by_relay();
    fixture.press(&pty, "HOLDTURN ASKTURN\r");
    fixture.turns_hold("ASKTURN");
    fixture.cut(&pty, &links);
    fixture.release();
    fixture.shows(&pty, ALLOW);
    assert!(!fixture.screen(&pty.output).contains(WAITING));
    fixture.deny(&pty);
    fixture.enter(&pty, "last-zq", REPLY);
}

#[test]
fn a_line_typed_before_a_queued_drop_does_not_answer_it() {
    let (fixture, _child, pty) = typed_before("/thread drop auth");
    fixture.asks(&pty, "Drop thread");
    let screen = fixture.screen(&pty.output);
    assert!(!screen.contains("dropped thread"), "{screen}");
    fixture.type_keys(&pty, "\r");
    fixture.shows(&pty, "Drop thread");
    sleep(SETTLE);
    fixture.type_keys(&pty, "n\r");
    fixture.shows(&pty, "cancelled, nothing sent");
    fixture.turns_hold("\"y\"");
    assert_eq!(threads(&fixture).len(), 1);
}

#[test]
fn a_line_typed_before_a_queued_merge_does_not_answer_it() {
    let (fixture, _child, pty) = typed_before("/thread merge auth");
    fixture.asks(&pty, "merge auth into main?");
    assert!(!fixture.merged(), "{}", fixture.screen(&pty.output));
}

#[test]
fn a_line_typed_before_a_queued_close_does_not_answer_it() {
    let (fixture, _child, pty) = typed_before("/thread close");
    fixture.asks(
        &pty,
        "merge auth (t1) into main? 1 curator call, up to 3 [y/n]",
    );
    assert!(!fixture.merged(), "{}", fixture.screen(&pty.output));
}

#[test]
fn ctrl_c_while_a_queued_drop_waits_sends_nothing() {
    let (fixture, _child, pty) = typed_before("/thread drop auth");
    fixture.shows(&pty, WAITING);
    fixture.press(&pty, "\x03");
    fixture.press(&pty, "\x03");
    fixture.shows(&pty, "cancelled, nothing sent");
    assert!(!fixture.screen(&pty.output).contains("Drop thread"));
    assert_eq!(threads(&fixture).len(), 1);
}

#[test]
fn a_client_stopped_while_a_queued_drop_waits_saves_the_line() {
    let (fixture, mut child, pty) = typed_before("/thread drop auth");
    fixture.shows(&pty, WAITING);
    child.stop();
    fixture.shows(&pty, "1 queued message not sent; saved to history.");
    assert!(fixture.read("store/history.txt").ends_with("\ny\n"));
    assert_eq!(threads(&fixture).len(), 1);
}

#[test]
fn a_read_only_command_runs_during_the_turn() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN");
    fixture.queue_line(&pty, "/workers", "No live workers.");
    fixture.queue_line(&pty, "/help", "Topics: /help <command>");
    fixture.release();
    fixture.enter(&pty, "last-zq", REPLY);
    assert_eq!(fixture.turn_count(), 2);
}

#[test]
fn a_busy_refusal_returns_the_queued_line() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN");
    let (_other_child, other) = fixture.attach();
    fixture.draft(&pty, "queued-zq");
    fixture.release();
    fixture.press(&other, "");
    fs::remove_file(fixture.root().join("release")).expect("hold again");
    fixture.press(&other, "HOLDTURN other-zq\r");
    fixture.turns_hold("other-zq");
    fixture.type_keys(&pty, "\r");
    fixture.shows(&pty, "main is busy");
    fixture.release();
    fixture.press(&other, "");
    fixture.line_is_at_the_prompt(&pty);
}

#[test]
fn a_stopped_client_saves_the_queued_line() {
    let fixture = Fixture::start();
    let (mut child, pty) = fixture.held_turn("HOLDTURN");
    fixture.queue_line(&pty, "queued-zq", "queued 1");
    fixture.draft(&pty, "draft-zq");
    child.stop();
    fixture.shows(&pty, "2 queued messages not sent; saved to history.");
    let history = fixture.read("store/history.txt");
    assert!(history.ends_with("queued-zq\ndraft-zq\n"), "{history}");
    assert_eq!(fixture.turn_count(), 1);
}

impl Fixture {
    pub(super) fn propose(&self, id: &str) {
        let task: Task = serde_json::from_value(json!({
            "id": id, "kind": "command", "command": "true", "follow_up": null,
            "at": "2099-01-01T00:00:00Z", "timeout_secs": null, "status": "proposed", "late": false
        }))
        .expect("task");
        let store = ScheduleStore::new(self.store().join("schedule"));
        store.save(&task).expect("save task");
    }

    pub(super) fn plan(&self, step: &str) {
        let dir = self.store().join("send-it");
        fs::create_dir(&dir).expect("plan dir");
        let criterion = "criterion = { kind = \"judge\", question = \"q\" }";
        let plan = format!("goal = \"g\"\n[[steps]]\ndo = \"{step}\"\n{criterion}\n");
        fs::write(dir.join("run.toml"), plan).expect("plan");
    }

    fn unsent_line(&self, pty: &Pty, line: &str) {
        let turns = self.turn_count();
        self.press(pty, "-kept");
        sleep(SETTLE);
        assert_eq!(self.turn_count(), turns, "{}", self.read("turns.log"));
        self.enter(pty, "", REPLY);
        self.turns_hold(&format!("{line}-kept"));
        assert_eq!(self.turn_count(), turns + 1);
    }

    pub(super) fn hold_then_type(&self, keys: &str, report: &str) -> (Reaped, Pty) {
        let (child, pty) = self.attach();
        self.enter(&pty, "/hold w1", "holding for w1");
        self.type_keys(&pty, keys);
        sleep(SETTLE);
        self.report(&self.store(), "w1", report);
        (child, pty)
    }

    fn run_typing(&self, step: &str, keys: &str) -> (Reaped, Pty) {
        self.plan(step);
        let (child, pty) = self.attach();
        self.enter(&pty, "/send-it status", "to approve");
        self.enter(&pty, "/send-it go", "step 1");
        self.turns_hold("HOLDTURN");
        self.type_keys(&pty, keys);
        sleep(SETTLE);
        (child, pty)
    }

    pub(super) fn run_then_type(&self, step: &str, keys: &str) -> (Reaped, Pty) {
        let run = self.run_typing(step, keys);
        self.release();
        run
    }
}

#[test]
fn a_line_typed_during_a_hold_does_not_answer_its_turn() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.hold_then_type("a\r", "ASKTURN");
    fixture.asks(&pty, ALLOW);
    assert_eq!(fixture.read("received.log"), "");
    fixture.queue_line(&pty, "-zq", "queued 1");
    fixture.shows(&pty, ALLOW);
    fixture.deny(&pty);
    fixture.unsent_line(&pty, "a-zq");
}

#[test]
fn a_line_typed_during_a_hold_does_not_arm_a_schedule() {
    let fixture = Fixture::start();
    fixture.propose("p1");
    let (_child, pty) = fixture.hold_then_type("y\r", "plain");
    fixture.asks(&pty, "Arm it?");
    let screen = fixture.screen(&pty.output);
    assert!(!screen.contains("Armed p1"), "{screen}");
}

#[test]
fn a_line_typed_during_a_run_does_not_answer_its_turn() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.run_then_type("HOLDTURN ASKTURN", "a\r");
    fixture.asks(&pty, ALLOW);
    assert_eq!(fixture.read("received.log"), "");
    fixture.queue_line(&pty, "-zq", "queued 1");
    fixture.shows(&pty, ALLOW);
    fixture.deny(&pty);
    fixture.shows(&pty, "send-it STOPPED");
    fixture.unsent_line(&pty, "a-zq");
}

#[test]
fn a_line_typed_during_a_run_does_not_arm_a_schedule() {
    let fixture = Fixture::start();
    fixture.propose("p1");
    let (_child, pty) = fixture.run_then_type("HOLDTURN", "y\r");
    fixture.asks(&pty, "Arm it?");
    let screen = fixture.screen(&pty.output);
    assert!(!screen.contains("Armed p1"), "{screen}");
}

#[test]
fn a_line_typed_before_a_queued_edit_does_not_reach_the_editor() {
    let (fixture, _child, pty) = typed_before("/send-it edit");
    fixture.wait_for("the editor or the notice", |f| {
        let waits = f.screen(&pty.output).contains(WAITING);
        (waits || f.root().join("editing").exists()).then_some(())
    });
    sleep(SETTLE);
    assert_eq!(fixture.read("edited"), "");
    fixture.type_keys(&pty, "\r");
    fixture.wait_for("the editor", |f| {
        f.root().join("editing").exists().then_some(())
    });
    fixture.type_keys(&pty, "z\r");
    fixture.wait_for("the edit", |f| (f.read("edited") == "z").then_some(()));
    fixture.unsent_line(&pty, "y");
}

#[test]
fn an_unfinished_line_typed_during_a_hold_waits_for_the_person() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.hold_then_type("use option ", "ASKTURN");
    fixture.shows(&pty, WAITING);
    assert!(!fixture.screen(&pty.output).contains(ALLOW));
    fixture.queue_line(&pty, "a", "queued 1");
    fixture.shows(&pty, ALLOW);
    sleep(SETTLE);
    assert_eq!(fixture.read("received.log"), "");
    fixture.deny(&pty);
    fixture.unsent_line(&pty, "use option a");
}

#[test]
fn a_held_question_shows_at_once_when_nothing_is_typed() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.hold_then_type("", "ASKTURN");
    fixture.shows(&pty, ALLOW);
    assert!(!fixture.screen(&pty.output).contains(WAITING));
    fixture.deny(&pty);
    fixture.enter(&pty, "last-zq", REPLY);
}

#[test]
fn ctrl_c_while_a_held_question_waits_leaves_it_unasked() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.hold_then_type("a\r", "ASKTURN");
    fixture.shows(&pty, WAITING);
    fixture.press(&pty, "\x03");
    fixture.press(&pty, "\x03");
    sleep(SETTLE);
    fixture.press(&pty, "last-zq");
    assert!(!fixture.screen(&pty.output).contains(ALLOW));
    assert!(!fixture.read("received.log").contains("allow"));
    fixture.type_keys(&pty, "\r");
    fixture.turns_hold("last-zq");
}

#[test]
fn ctrl_c_still_takes_over_a_run() {
    let fixture = Fixture::start();
    let (child, pty) = fixture.run_typing("HOLDTURN", "a\r");
    sigint(&child);
    fixture.shows(&pty, "send-it STOPPED");
    fixture.release();
    assert_eq!(fixture.turn_count(), 1);
}

#[test]
fn a_client_stopped_while_a_queued_edit_waits_opens_no_editor() {
    let (fixture, mut child, pty) = typed_before("/send-it edit");
    fixture.shows(&pty, WAITING);
    child.stop();
    fixture.shows(&pty, "1 queued message not sent; saved to history.");
    assert!(fixture.read("store/history.txt").ends_with("\ny\n"));
    assert!(!fixture.root().join("editing").exists());
}

#[test]
fn ctrl_c_while_a_queued_edit_waits_opens_no_editor() {
    let (fixture, _child, pty) = typed_before("/send-it edit");
    fixture.shows(&pty, WAITING);
    fixture.press(&pty, "\x03");
    fixture.press(&pty, "\x03");
    sleep(SETTLE);
    fixture.enter(&pty, "last-zq", REPLY);
    assert!(!fixture.root().join("editing").exists());
}

#[test]
fn ctrl_c_after_a_reconnect_cancels_the_turn_the_client_sent() {
    let mut fixture = Fixture::start();
    let (child, pty, links) = fixture.attach_by_relay();
    fixture.press(&pty, "HOLDTURN\r");
    fixture.turns_hold("HOLDTURN");
    fixture.cut(&pty, &links);
    sigint(&child);
    let cancelled = || {
        let sent = links.sent.lock().expect("sent");
        String::from_utf8_lossy(&sent).contains(r#""type":"cancel""#)
    };
    let stopped = "stopped watching, the turn goes on";
    fixture.wait_for("a cancel or the stopped line", |f| {
        (cancelled() || f.screen(&pty.output).contains(stopped)).then_some(())
    });
    assert!(cancelled(), "{}", fixture.screen(&pty.output));
    fixture.release();
    fixture.wait_for("the prompt", |_| pty.prompts().then_some(()));
    assert!(!fixture.screen(&pty.output).contains(stopped));
}

fn links_pair() -> (tempfile::TempDir, UnixListener, PathBuf, Links) {
    let dir = tempfile::tempdir().expect("temp dir");
    let serve_path = dir.path().join("serve.sock");
    let relay_path = dir.path().join("relay.sock");
    let serve = UnixListener::bind(&serve_path).expect("serve listener");
    let listener = UnixListener::bind(&relay_path).expect("relay listener");
    let links = relay(listener, serve_path);
    (dir, serve, relay_path, links)
}

fn connect_links(serve: &UnixListener, relay_path: &Path) -> (UnixStream, UnixStream) {
    let mut client = UnixStream::connect(relay_path).expect("connect relay");
    let (mut upstream, _) = serve.accept().expect("accept upstream");
    client
        .set_read_timeout(Some(DEADLINE))
        .expect("client timeout");
    upstream
        .set_read_timeout(Some(Duration::from_millis(200)))
        .expect("upstream timeout");
    upstream.write_all(b"ok").expect("write probe");
    let mut probe = [0u8; 2];
    client.read_exact(&mut probe).expect("read probe");
    assert_eq!(&probe, b"ok");
    client
        .set_read_timeout(Some(Duration::from_millis(200)))
        .expect("client timeout");
    (client, upstream)
}

#[test]
fn links_cut_fails_fast_when_no_link_is_open() {
    let (_dir, serve, relay_path, links) = links_pair();
    let empty_cut = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| links.cut()));
    assert!(empty_cut.is_err(), "cut must panic when no link is open");
    let (mut client, mut upstream) = connect_links(&serve, &relay_path);
    links.cut();
    let mut buf = [0u8; 8];
    let client_eof = client.read(&mut buf);
    assert!(
        matches!(client_eof, Ok(0)),
        "cut client must see EOF, got: {client_eof:?}"
    );
    let upstream_eof = upstream.read(&mut buf);
    assert!(
        matches!(upstream_eof, Ok(0)),
        "cut upstream must see EOF, got: {upstream_eof:?}"
    );
    let second_cut = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| links.cut()));
    assert!(
        second_cut.is_err(),
        "second cut with no open link must panic"
    );
}

#[test]
fn dropping_links_closes_all_relay_handles() {
    let (_dir, serve, relay_path, links) = links_pair();
    let (mut client, mut upstream) = connect_links(&serve, &relay_path);
    drop(links);
    let mut buf = [0u8; 8];
    let client_eof = client.read(&mut buf);
    assert!(
        matches!(client_eof, Ok(0)),
        "dropping links must close client with EOF, got: {client_eof:?}"
    );
    let upstream_eof = upstream.read(&mut buf);
    assert!(
        matches!(upstream_eof, Ok(0)),
        "dropping links must close upstream with EOF, got: {upstream_eof:?}"
    );
}
