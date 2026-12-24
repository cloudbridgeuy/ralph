use super::*;
use std::cell::RefCell;
use std::io::ErrorKind;
use std::net::Shutdown;
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Weak;
use std::thread::JoinHandle;

const CTRL_D: &str = "\x04";
const SHORT_LIVENESS: Duration = Duration::from_millis(600);
const PIPE_POLL: Duration = Duration::from_millis(50);

struct Link {
    client: Option<UnixStream>,
    upstream: UnixStream,
    stop: Arc<AtomicBool>,
    pumps: Vec<JoinHandle<()>>,
}

impl Link {
    fn stop_client(&mut self) {
        let Some(client) = self.client.take() else {
            return;
        };
        self.stop.store(true, Ordering::Release);
        let _ = client.shutdown(Shutdown::Both);
        drop(client);
        for pump in self.pumps.drain(..) {
            let _ = pump.join();
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stop_client();
        let _ = self.upstream.shutdown(Shutdown::Both);
    }
}

#[derive(Default)]
pub(super) struct Relay {
    links: Arc<Mutex<Vec<Link>>>,
}

impl Relay {
    fn open(listener: UnixListener, serve: PathBuf) -> Self {
        let relay = Self::default();
        let open: Weak<Mutex<Vec<Link>>> = Arc::downgrade(&relay.links);
        std::thread::spawn(move || {
            for client in listener.incoming().map_while(Result::ok) {
                let Some(links) = open.upgrade() else {
                    break;
                };
                let upstream = UnixStream::connect(&serve).expect("serve");
                let stop = Arc::new(AtomicBool::new(false));
                let mut guard = links.lock().expect("links");
                let pumps = vec![
                    pipe(
                        client.try_clone().expect("client"),
                        upstream.try_clone().expect("upstream"),
                        Arc::clone(&stop),
                        false,
                    ),
                    pipe(
                        upstream.try_clone().expect("upstream"),
                        client.try_clone().expect("client"),
                        Arc::clone(&stop),
                        true,
                    ),
                ];
                guard.push(Link {
                    client: Some(client),
                    upstream,
                    stop,
                    pumps,
                });
            }
        });
        relay
    }

    fn freeze(&self) {
        let frozen: Vec<_> = {
            let mut links = self.links.lock().expect("links");
            links
                .iter_mut()
                .filter_map(|link| {
                    let client = link.client.take()?;
                    Some((
                        client,
                        Arc::clone(&link.stop),
                        std::mem::take(&mut link.pumps),
                    ))
                })
                .collect()
        };
        assert!(!frozen.is_empty(), "relay had no open client to freeze");
        for (client, stop, pumps) in frozen {
            stop.store(true, Ordering::Release);
            let _ = client.shutdown(Shutdown::Both);
            drop(client);
            for pump in pumps {
                let _ = pump.join();
            }
        }
    }

    pub(super) fn cut(&self) {
        let links: Vec<_> = self.links.lock().expect("links").drain(..).collect();
        assert!(!links.is_empty(), "relay had no open link to cut");
        for mut link in links {
            link.stop_client();
            let _ = link.upstream.shutdown(Shutdown::Both);
        }
    }
}

fn pipe(
    mut from: UnixStream,
    mut to: UnixStream,
    stop: Arc<AtomicBool>,
    closes: bool,
) -> JoinHandle<()> {
    from.set_read_timeout(Some(PIPE_POLL)).expect("timeout");
    std::thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        while !stop.load(Ordering::Acquire) {
            match from.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) if to.write_all(&chunk[..n]).is_err() => break,
                Ok(_) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                    ) => {}
                Err(_) => break,
            }
        }
        if closes && !stop.load(Ordering::Acquire) {
            let _ = to.shutdown(Shutdown::Both);
        }
    })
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

struct EditorRelay {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    ready: Arc<AtomicBool>,
    received: Arc<AtomicBool>,
}

impl EditorRelay {
    fn open(listener: UnixListener, path: PathBuf, serve: PathBuf) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let ready = Arc::new(AtomicBool::new(false));
        let received = Arc::new(AtomicBool::new(false));
        let (stopped, editor_ready, update_received) =
            (stop.clone(), ready.clone(), received.clone());
        let thread = std::thread::spawn(move || {
            let mut pumps = Vec::new();
            let mut streams = Vec::new();
            for client in listener.incoming().map_while(Result::ok) {
                if stopped.load(Ordering::Acquire) {
                    break;
                }
                let Ok(upstream) = UnixStream::connect(&serve) else {
                    break;
                };
                streams.push(client.try_clone().expect("client"));
                streams.push(upstream.try_clone().expect("upstream"));
                let mut input = client.try_clone().expect("client");
                let mut output = upstream.try_clone().expect("upstream");
                pumps.push(std::thread::spawn(move || {
                    let _ = std::io::copy(&mut input, &mut output);
                }));
                let ready = editor_ready.clone();
                let received = update_received.clone();
                pumps.push(std::thread::spawn(move || {
                    let mut client = client;
                    let mut snapshot: Option<Value> = None;
                    let mut remaining = 0;
                    let mut injected = false;
                    for line in BufReader::new(upstream).lines() {
                        let Ok(line) = line else { break };
                        let Ok(frame) = serde_json::from_str::<Value>(&line) else {
                            break;
                        };
                        if frame["body"]["type"] == "hold_progress"
                            && frame["body"]["workers"]
                                .as_array()
                                .is_some_and(|workers| !workers.is_empty())
                        {
                            snapshot = Some(frame.clone());
                        }
                        if writeln!(client, "{line}").is_err() {
                            break;
                        }
                        if frame["body"]["type"] == "pong" {
                            if remaining > 0 {
                                remaining -= 1;
                                if remaining == 0 {
                                    received.store(true, Ordering::Release);
                                }
                            } else if ready.load(Ordering::Acquire) && !injected {
                                if let Some(mut update) = snapshot.take() {
                                    update["body"]["workers"][0]["commits"] = json!(73);
                                    if writeln!(client, "{update}").is_err() {
                                        break;
                                    }
                                    remaining = 2;
                                    injected = true;
                                }
                            }
                        }
                    }
                }));
            }
            for stream in streams {
                let _ = stream.shutdown(Shutdown::Both);
            }
            for pump in pumps {
                let _ = pump.join();
            }
        });
        Self {
            path,
            stop,
            thread: Some(thread),
            ready,
            received,
        }
    }
}

impl Drop for EditorRelay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = UnixStream::connect(&self.path);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct EditorRelease(Option<File>);

impl EditorRelease {
    fn release(&mut self) {
        if let Some(mut input) = self.0.take() {
            let _ = input.write_all(b"\n");
        }
    }
}

impl Drop for EditorRelease {
    fn drop(&mut self) {
        self.release();
    }
}

#[test]
fn hold_progress_waits_for_draft_editor_exit() {
    let mut fixture = Fixture::start_with(
        "[serve]\nliveness_timeout_ms = 1500\n[chat]\neditor = [\"edit-hold-draft\"]\n",
    );
    fixture.script(
        "edit-hold-draft",
        r#"printf '\033[2J\033[HEDITOR-READY-ZQ\n'; IFS= read -r release; printf EDITED-ZQ >> "$1"; printf 'EDITOR-EXIT-ZQ\n'"#,
    );
    let owner = ralph_core::worker::HandoffFiles::opencode(&fixture.store(), "W1").owner;
    fs::create_dir_all(owner.parent().expect("owner parent")).expect("owner directory");
    fs::write(owner, "").expect("owner");
    let path = fixture.root().join("e.sock");
    let listener = UnixListener::bind(&path).expect("relay listener");
    let serve = std::mem::replace(&mut fixture.socket, path.clone());
    let relay = EditorRelay::open(listener, path, serve.clone());
    let (_child, pty) = fixture.prompt_pane(&[]);
    fixture.socket = serve;
    let from = pty.output.lock().expect("output").len();
    pty.keys().write_all(b"/hold W1\r").expect("hold");
    fixture.wait_for("initial hold progress", |f| {
        let raw = pty.output.lock().expect("output").clone();
        let text = String::from_utf8_lossy(&raw[from..]);
        (text.contains("\r\x1b[JW1 · held ") || f.visible(&pty.output).contains("W1 · held "))
            .then_some(())
    });
    let mut release = EditorRelease(Some(pty.keys()));
    pty.keys().write_all(b"draft-zq \x07").expect("open editor");
    fixture.wait_for("editor ready", |_| {
        let raw = pty.output.lock().expect("output");
        raw.windows(b"EDITOR-READY-ZQ".len())
            .any(|w| w == b"EDITOR-READY-ZQ")
            .then_some(())
    });
    relay.ready.store(true, Ordering::Release);
    fixture.wait_for("hold update and subsequent pongs", |_| {
        relay.received.load(Ordering::Acquire).then_some(())
    });
    release.release();
    fixture.wait_for("editor exit", |_| {
        let raw = pty.output.lock().expect("output");
        raw.windows(b"EDITOR-EXIT-ZQ".len())
            .any(|w| w == b"EDITOR-EXIT-ZQ")
            .then_some(())
    });
    let raw = pty.output.lock().expect("output").clone();
    let raw = String::from_utf8_lossy(&raw);
    let interval = raw
        .split_once("EDITOR-READY-ZQ")
        .expect("ready marker")
        .1
        .split_once("EDITOR-EXIT-ZQ")
        .expect("exit marker")
        .0;
    assert!(!interval.contains("W1 · held "), "{interval:?}");
    assert!(!interval.contains("73 commits"), "{interval:?}");
    assert!(!interval.contains('\x1b'), "{interval:?}");
    fixture.wait_for("restored draft and hold progress", |f| {
        let screen = f.visible(&pty.output);
        (screen.contains("draft-zq")
            && screen.contains("EDITED-ZQ")
            && screen.contains("73 commits"))
        .then_some(())
    });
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
    prompt.keys().write_all(b"ASKTURN\r").expect("turn");
    fixture.wait_for("permission ready", |f| {
        f.visible(&prompt.output)
            .contains("y/n/a + Enter · ?")
            .then_some(())
    });
    fixture.posts_question("while-open-zq");
    fixture.shows(&output, "while-open-zq");
    fixture.sounds_reach(1);
    assert_eq!(fixture.sounds(), 1);
    prompt.keys().write_all(b"n\r").expect("answer");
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

fn relay_pair() -> (tempfile::TempDir, UnixListener, PathBuf, Relay) {
    let dir = tempfile::tempdir().expect("temp dir");
    let serve_path = dir.path().join("serve.sock");
    let relay_path = dir.path().join("relay.sock");
    let serve = UnixListener::bind(&serve_path).expect("serve listener");
    let listener = UnixListener::bind(&relay_path).expect("relay listener");
    let relay = Relay::open(listener, serve_path);
    (dir, serve, relay_path, relay)
}

fn connect_through(serve: &UnixListener, relay_path: &Path) -> (UnixStream, UnixStream) {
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
fn relay_freeze_closes_all_client_handles_while_keeping_upstream_open() {
    let (_dir, serve, relay_path, relay) = relay_pair();
    let (mut client, mut upstream) = connect_through(&serve, &relay_path);
    relay.freeze();
    let mut buf = [0u8; 8];
    let client_eof = client.read(&mut buf);
    assert!(
        matches!(client_eof, Ok(0)),
        "frozen client must see EOF, got: {client_eof:?}"
    );
    let err = upstream
        .read(&mut buf)
        .expect_err("upstream must stay open while relay lives");
    assert!(
        matches!(
            err.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        ),
        "unexpected upstream error: {err}"
    );
    drop(relay);
    let after_drop = upstream.read(&mut buf);
    assert!(
        matches!(after_drop, Ok(0)),
        "dropping a frozen relay must release upstream with EOF, got: {after_drop:?}"
    );
}

#[test]
fn relay_cut_and_freeze_fail_fast_when_no_link_is_open() {
    let (_dir, serve, relay_path, relay) = relay_pair();
    let empty_freeze = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| relay.freeze()));
    assert!(
        empty_freeze.is_err(),
        "freeze must panic when no client link is open"
    );
    let empty_cut = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| relay.cut()));
    assert!(
        empty_cut.is_err(),
        "cut must panic when no client link is open"
    );
    let (mut client, mut upstream) = connect_through(&serve, &relay_path);
    relay.cut();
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
    let second_cut = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| relay.cut()));
    assert!(
        second_cut.is_err(),
        "second cut with no open link must panic"
    );
}
