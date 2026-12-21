use super::*;
use std::cell::RefCell;
use std::net::Shutdown;
use std::os::unix::net::UnixListener;

const CTRL_D: &str = "\x04";
const SHORT_LIVENESS: Duration = Duration::from_millis(600);

#[derive(Clone, Default)]
pub(super) struct Relay {
    clients: Arc<Mutex<Vec<UnixStream>>>,
    kept: Arc<Mutex<Vec<UnixStream>>>,
}

impl Relay {
    fn open(listener: UnixListener, serve: PathBuf) -> Self {
        let relay = Self::default();
        let open = relay.clone();
        std::thread::spawn(move || {
            for client in listener.incoming().map_while(Result::ok) {
                let upstream = UnixStream::connect(&serve).expect("serve");
                pipe(&client, &upstream, false);
                pipe(&upstream, &client, true);
                open.kept.lock().expect("kept").push(upstream);
                open.clients.lock().expect("clients").push(client);
            }
        });
        relay
    }

    fn freeze(&self) {
        for client in self.clients.lock().expect("clients").drain(..) {
            let _ = client.shutdown(Shutdown::Both);
        }
    }

    pub(super) fn cut(&self) {
        self.freeze();
        for upstream in self.kept.lock().expect("kept").drain(..) {
            let _ = upstream.shutdown(Shutdown::Both);
        }
    }
}

fn pipe(from: &UnixStream, to: &UnixStream, closes: bool) {
    let (mut from, mut to) = (from.try_clone().expect("from"), to.try_clone().expect("to"));
    std::thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        while let Ok(n) = from.read(&mut chunk) {
            if n == 0 || to.write_all(&chunk[..n]).is_err() {
                break;
            }
        }
        if closes {
            let _ = to.shutdown(Shutdown::Both);
        }
    });
}

impl Fixture {
    pub(super) fn by_relay<T>(&mut self, name: &str, spawn: impl FnOnce(&Self) -> T) -> (T, Relay) {
        let relayed = self.root().join(name);
        let listener = UnixListener::bind(&relayed).expect("relay");
        let serve = std::mem::replace(&mut self.socket, relayed);
        let relay = Relay::open(listener, serve.clone());
        let spawned = spawn(self);
        self.socket = serve;
        (spawned, relay)
    }

    pub(super) fn count(&self, pty: &Pty, text: &str) -> usize {
        self.screen(&pty.output).matches(text).count()
    }

    fn shows_times(&self, pty: &Pty, text: &str, times: usize) {
        self.wait_for(&format!("{text:?} {times} times"), |f| {
            (f.count(pty, text) >= times).then_some(())
        });
    }

    fn output_alone(&self) -> std::process::Output {
        let socket = self.socket.to_string_lossy().into_owned();
        command(self.root(), &["chat", "--connect", &socket, "--output"])
            .output()
            .expect("run")
    }

    pub(super) fn spawn_output_alone(&self) -> (Reaped, Pty) {
        let pty = Pty::open();
        let socket = self.socket.to_string_lossy().into_owned();
        let mut child = command(self.root(), &["chat", "--connect", &socket, "--output"]);
        pty.attach(&mut child);
        (Reaped(child.spawn().expect("spawn output pane")), pty)
    }
}

fn running(child: &mut Reaped) -> bool {
    matches!(child.0.try_wait(), Ok(None))
}

#[test]
fn an_output_pane_started_before_its_prompt_pane_waits_and_then_attaches() {
    let fixture = Fixture::start();
    let (mut child, output) = fixture.spawn_output_pane("early-zq");
    fixture.shows(&output, "waiting for prompt `early-zq`");
    assert!(running(&mut child));
    let (_prompt, prompt) = fixture.prompt_pane(&["--pair", "early-zq"]);
    fixture.shows(&output, "following early-zq ――");
    fixture.pane_sends(&prompt, "early-sent-zq");
    fixture.shows(&output, "you: early-sent-zq");
    fixture.shows(&output, REPLY);
}

fn outlives(fixture: &Fixture, pair: &str, leave: impl FnOnce(Reaped, &Pty)) {
    let (prompt_child, prompt) = fixture.prompt_pane(&["--pair", pair]);
    let (mut child, output) = fixture.output_pane(pair);
    leave(prompt_child, &prompt);
    fixture.shows(&output, &format!("prompt `{pair}` left"));
    assert!(running(&mut child), "{}", fixture.screen(&output.output));
    let (_again, again) = fixture.prompt_pane(&["--pair", pair]);
    fixture.shows_times(&output, &format!("following {pair} ――"), 2);
    fixture.pane_sends(&again, "came-back-zq");
    fixture.shows(&output, "you: came-back-zq");
    fixture.shows(&output, REPLY);
    assert!(running(&mut child));
}

#[test]
fn an_output_pane_stays_when_its_prompt_pane_closes_and_reattaches_when_it_returns() {
    let fixture = Fixture::start();
    outlives(&fixture, "close-zq", |mut child, prompt| {
        fixture.press(prompt, CTRL_D);
        assert!(child.0.wait().expect("prompt pane").success());
    });
}

#[test]
fn an_output_pane_stays_when_its_prompt_pane_crashes_and_reattaches_when_it_returns() {
    let fixture = Fixture::start();
    outlives(&fixture, "crash-zq", |mut child, _| {
        child.0.kill().expect("kill prompt pane");
        child.0.wait().expect("reap prompt pane");
    });
}

#[test]
fn an_output_flag_alone_attaches_to_the_only_prompt_pane() {
    let fixture = Fixture::start();
    let (_prompt, prompt) = fixture.prompt_pane(&["--pair", "only-zq"]);
    let (_output, output) = fixture.spawn_output_alone();
    fixture.shows(&output, "following only-zq ――");
    fixture.pane_sends(&prompt, "only-sent-zq");
    fixture.shows(&output, "you: only-sent-zq");
}

#[test]
fn an_output_flag_alone_refuses_with_no_prompt_pane_or_several_and_lists_the_ids() {
    let fixture = Fixture::start();
    let none = fixture.output_alone();
    let said = String::from_utf8_lossy(&none.stderr).into_owned();
    assert!(!none.status.success(), "{said}");
    assert!(said.contains("no prompt pane is connected"), "{said}");
    let (_first, _one) = fixture.prompt_pane(&["--pair", "one-zq"]);
    let (_second, _two) = fixture.prompt_pane(&["--pair", "two-zq"]);
    let several = fixture.output_alone();
    let said = String::from_utf8_lossy(&several.stderr).into_owned();
    assert!(!several.status.success(), "{said}");
    assert!(said.contains("one-zq") && said.contains("two-zq"), "{said}");
    assert!(said.contains("--follow"), "{said}");
}

#[test]
fn an_output_pane_recovers_from_a_short_drop_with_no_lost_or_repeated_output() {
    let mut fixture = Fixture::start();
    let (_prompt, prompt) = fixture.prompt_pane(&["--pair", "drop-zq"]);
    let ((mut child, output), relay) = fixture.by_relay("out.sock", |f| f.output_pane("drop-zq"));
    fixture.press(&prompt, "HALFWAY HOLDTURN\r");
    fixture.shows(&output, "HALFREPLY-ZK9Q");
    relay.cut();
    fixture.shows(&output, "reconnected");
    fixture.release();
    fixture.shows(&output, REPLY);
    fixture.turn_ends();
    fixture.pane_sends(&prompt, "after-drop-zq");
    fixture.shows(&output, "you: after-drop-zq");
    fixture.shows_times(&output, REPLY, 2);
    let screen = fixture.screen(&output.output);
    assert_eq!(
        screen.matches("you: HALFWAY HOLDTURN").count(),
        1,
        "{screen}"
    );
    assert_eq!(screen.matches("HALFREPLY-ZK9Q").count(), 1, "{screen}");
    assert_eq!(screen.matches(REPLY).count(), 2, "{screen}");
    assert!(running(&mut child));
}

#[test]
fn a_prompt_pane_recovers_from_a_short_drop_and_its_output_pane_keeps_following() {
    let mut fixture = Fixture::start();
    let ((_prompt, prompt), relay) =
        fixture.by_relay("prompt.sock", |f| f.prompt_pane(&["--pair", "net-zq"]));
    let (_output, output) = fixture.output_pane("net-zq");
    relay.cut();
    fixture.shows(&prompt, "reconnected");
    fixture.pane_sends(&prompt, "after-cut-zq");
    fixture.shows(&output, "you: after-cut-zq");
    fixture.shows(&output, REPLY);
}

#[test]
fn a_prompt_pane_gets_its_pair_id_back_before_serve_sees_the_old_link_die() {
    let mut fixture = Fixture::start();
    let ((mut child, prompt), relay) =
        fixture.by_relay("frozen.sock", |f| f.prompt_pane(&["--pair", "keep-zq"]));
    let (_output, output) = fixture.output_pane("keep-zq");
    relay.freeze();
    fixture.shows(&prompt, "reconnected");
    let screen = fixture.screen(&prompt.output);
    assert!(!screen.contains("already in use"), "{screen}");
    assert!(running(&mut child), "{screen}");
    fixture.pane_sends(&prompt, "after-freeze-zq");
    fixture.shows(&output, "you: after-freeze-zq");
}

#[test]
fn the_status_line_follows_facts_while_a_turn_runs() {
    let fixture = Fixture::start();
    let (_prompt, prompt) = fixture.pane_holds_a_turn("live-zq");
    fixture.report(&fixture.store(), "w1", "MID-TURN-REPORT-ZQ");
    fixture.wait_for("the unread count while the turn runs", |f| {
        f.last_status_line(&prompt).contains("📬").then_some(())
    });
    assert_eq!(fixture.turn_count(), 1);
    fixture.release();
    fixture.turn_ends();
}

#[test]
fn the_status_line_never_says_idle_while_a_turn_runs() {
    let fixture = Fixture::start();
    let (_prompt, prompt) = fixture.pane_holds_a_turn("calm-zq");
    let line = fixture.last_status_line(&prompt);
    assert!(line.contains("turn running"), "{line}");
    assert!(!line.contains("IDLE"), "{line}");
    fixture.release();
    fixture.turn_ends();
}

#[test]
fn an_output_pane_says_so_when_serve_shuts_down() {
    let mut fixture = Fixture::start();
    let (_prompt, _pty) = fixture.prompt_pane(&["--pair", "bye-zq"]);
    let (mut child, output) = fixture.output_pane("bye-zq");
    fixture.serve.stop();
    fixture.shows(&output, "ralph serve is shutting down");
    child.0.wait().expect("output pane");
}

#[test]
fn an_output_pane_still_follows_when_its_prompt_pane_rejoins_after_the_liveness_window() {
    let config = format!(
        "[serve]\nliveness_timeout_ms = {}\n",
        SHORT_LIVENESS.as_millis()
    );
    let fixture = Fixture::start_with(&config);
    let (mut prompt_child, prompt) = fixture.prompt_pane(&["--pair", "late-zq"]);
    let (child, output) = fixture.output_pane("late-zq");
    let followed = Instant::now();
    fixture.press(&prompt, CTRL_D);
    assert!(prompt_child.0.wait().expect("prompt pane").success());
    fixture.shows(&output, "prompt `late-zq` left");
    fixture.wait_for("the liveness window to pass", |_| {
        (followed.elapsed() > SHORT_LIVENESS).then_some(())
    });
    let (_again, again) = fixture.prompt_pane(&["--pair", "late-zq"]);
    let child = RefCell::new(child);
    let following = "following late-zq ――";
    fixture.wait_for("the output pane to follow again or exit", |f| {
        (f.count(&output, following) >= 2 || !running(&mut child.borrow_mut())).then_some(())
    });
    assert!(
        running(&mut child.borrow_mut()),
        "{}",
        fixture.screen(&output.output)
    );
    fixture.pane_sends(&again, "came-back-late-zq");
    fixture.shows(&output, "you: came-back-late-zq");
    fixture.shows(&output, REPLY);
    assert!(running(&mut child.borrow_mut()));
}

#[cfg(target_os = "macos")]
impl Fixture {
    fn start_with_stub_sound() -> Self {
        let fixture = Self::start();
        for name in ["afplay", "osascript"] {
            let log = fixture.root().join("alerts.log");
            let body = format!("printf '{name}\\n' >> '{}'", log.display());
            fixture.script(name, &body);
        }
        fixture
    }

    fn posts_question(&self, text: &str) {
        let report: Report = serde_json::from_value(json!({
            "worker": "w1", "at": "2026-01-01T00:00:00Z", "status": "question", "text": text
        }))
        .expect("report");
        Inbox::new(self.store().join(INBOX_DIR))
            .post(&report, 1)
            .expect("post report");
    }

    fn sounds(&self) -> usize {
        self.read("alerts.log").matches("afplay").count()
    }

    fn sounds_reach(&self, times: usize) {
        self.wait_for(&format!("{times} sounds"), |f| {
            (f.sounds() >= times).then_some(())
        });
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_question_report_alerts_while_the_pane_asks() {
    let fixture = Fixture::start_with_stub_sound();
    let (_prompt, prompt) = fixture.prompt_pane(&["--pair", "open-zq"]);
    let (_output, output) = fixture.output_pane("open-zq");
    fixture.press(&prompt, "ASKTURN\r");
    fixture.shows(&prompt, "answer pending: y/n/a");
    fixture.posts_question("while-open-zq");
    fixture.shows(&output, "while-open-zq");
    let end = Instant::now() + DEADLINE;
    while fixture.sounds() == 0 && Instant::now() < end {
        sleep(POLL);
    }
    assert_eq!(fixture.sounds(), 1);
    prompt.keys().write_all(b"n").expect("answer");
    fixture.shows(&output, "answered: n");
    fixture.turn_ends();
    fixture.pane_sends(&prompt, "after-ask-zq");
    assert_eq!(fixture.sounds(), 1);
}

#[cfg(target_os = "macos")]
#[test]
fn a_split_question_rings_once() {
    let fixture = Fixture::start_with_stub_sound();
    let (_prompt, _pty) = fixture.prompt_pane(&["--pair", "once-zq"]);
    let (_output, output) = fixture.output_pane("once-zq");
    fixture.posts_question("first-zq");
    fixture.shows(&output, "first-zq");
    fixture.sounds_reach(1);
    fixture.posts_question("second-zq");
    fixture.shows(&output, "second-zq");
    fixture.sounds_reach(2);
    assert_eq!(fixture.sounds(), 2);
}

#[cfg(target_os = "macos")]
#[test]
fn a_report_missed_by_a_cut_prompt_pane_rings_once_after_reconnect() {
    let mut fixture = Fixture::start_with_stub_sound();
    let ((_prompt, prompt), relay) =
        fixture.by_relay("ring.sock", |f| f.prompt_pane(&["--pair", "ring-zq"]));
    let (_output, output) = fixture.output_pane("ring-zq");
    relay.cut();
    fixture.posts_question("missed-zq");
    fixture.shows(&output, "missed-zq");
    fixture.shows(&prompt, "reconnected");
    fixture.sounds_reach(1);
    fixture.pane_sends(&prompt, "after-ring-zq");
    fixture.shows(&output, "you: after-ring-zq");
    assert_eq!(fixture.sounds(), 1);
}
