use super::*;
use std::os::unix::net::UnixListener;

const PNG_1X1: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D', b'R',
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, b'I', b'D', b'A', b'T', 0x78, 0x9c, 0x63, 0x60, 0x60, 0x60, 0xf8,
    0x0f, 0x00, 0x01, 0x04, 0x01, 0x00, 0x18, 0xdd, 0x8d, 0xb4, 0x00, 0x00, 0x00, 0x00, b'I', b'E',
    b'N', b'D', 0xae, 0x42, 0x60, 0x82,
];

fn start_proxy(upstream: PathBuf, proxy_path: PathBuf) -> Arc<Mutex<Vec<String>>> {
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let listener = UnixListener::bind(&proxy_path).expect("bind proxy");
    let seen_accept = Arc::clone(&seen);
    std::thread::spawn(move || {
        for incoming in listener.incoming().flatten() {
            let Ok(backend) = UnixStream::connect(&upstream) else {
                break;
            };
            let seen_c2s = Arc::clone(&seen_accept);
            let mut c_read = BufReader::new(incoming.try_clone().expect("clone client"));
            let mut b_write = backend.try_clone().expect("clone backend");
            std::thread::spawn(move || {
                let mut line = String::new();
                while c_read.read_line(&mut line).unwrap_or(0) > 0 {
                    if let Ok(val) = serde_json::from_str::<Value>(line.trim_end()) {
                        if let Some(kind) = val
                            .get("body")
                            .and_then(|body| body.get("type"))
                            .and_then(Value::as_str)
                        {
                            seen_c2s.lock().expect("seen").push(kind.to_string());
                        }
                    }
                    if b_write.write_all(line.as_bytes()).is_err() {
                        break;
                    }
                    line.clear();
                }
                let _ = b_write.shutdown(std::net::Shutdown::Write);
            });
            let mut b_read = backend;
            let mut c_write = incoming;
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut b_read, &mut c_write);
                let _ = c_write.shutdown(std::net::Shutdown::Write);
            });
        }
    });
    seen
}

fn answer_kitty_probe(pty: &Pty) {
    let mut keys = pty.keys();
    let output = Arc::clone(&pty.output);
    std::thread::spawn(move || {
        let end = Instant::now() + DEADLINE;
        while Instant::now() < end {
            let bytes = output.lock().expect("output").clone();
            if bytes.windows(3).any(|w| w == b"\x1b[c") {
                let _ = keys.write_all(b"\x1b_Gi=31;OK\x1b\\\x1b[?62c");
                let _ = keys.flush();
                return;
            }
            sleep(POLL);
        }
    });
}

#[test]
fn proxy_cross_host_session_never_sends_store_frame() {
    let fixture = Fixture::start();
    let repo = fixture.root().join("repo");
    fs::write(repo.join("doc.md"), "# Cross-Host Doc\n").expect("doc");
    fs::write(repo.join("rel.png"), PNG_1X1).expect("png");
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(&repo)
            .args(args)
            .output()
            .expect("git");
        assert!(out.status.success(), "git {args:?}: {:?}", out.stderr);
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test"]);
    fs::write(repo.join("tracked.txt"), "before\n").expect("tracked");
    git(&["add", "tracked.txt"]);
    git(&["commit", "-q", "-m", "init"]);
    fs::write(repo.join("tracked.txt"), "before\nremote-diff-line\n").expect("tracked edit");
    // Override stub so RELIMAGE replies with a relative image path only present in server's repo.
    let stub = fixture.root().join("bin/claude");
    let original = fs::read_to_string(&stub).expect("read stub");
    let patched = original.replace(
        "*PICTURE*) next='\\n\\n![shot]('\"$D\"'/pic.png)\\n\\n![gone]('\"$D\"'/gone.png)';;",
        "*PICTURE*) next='\\n\\n![shot]('\"$D\"'/pic.png)\\n\\n![gone]('\"$D\"'/gone.png)';; *RELIMAGE*) next='\\n\\n![rel](rel.png)';;",
    );
    assert_ne!(patched, original, "stub patch did not match");
    fs::write(&stub, patched).expect("write stub");

    let client_host = tempfile::tempdir().expect("client host");
    let client_home = client_host.path().join("home");
    let client_cfg = client_host.path().join("config");
    let client_cwd = client_host.path().join("empty");
    fs::create_dir_all(&client_home).expect("home");
    fs::create_dir_all(&client_cfg).expect("cfg");
    fs::create_dir_all(&client_cwd).expect("cwd");
    // Use `cat` as pager so `/diff now` prints cleanly to the PTY without blocking in `less`.
    let proxy_sock = client_host.path().join("proxy.sock");
    let recorded = start_proxy(fixture.socket.clone(), proxy_sock.clone());

    let pty = Pty::open();
    answer_kitty_probe(&pty);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ralph"));
    cmd.args([
        "chat",
        "--connect",
        proxy_sock.to_str().expect("proxy path"),
        "--no-inbox-sound",
        "--no-inbox-notification",
    ])
    .env_clear()
    .env("HOME", &client_home)
    .env("RALPH_CONFIG_DIR", &client_cfg)
    .env("PATH", "/usr/bin:/bin")
    .env("PAGER", "cat")
    .env("TERM", "xterm-256color")
    .env("LANG", "en_US.UTF-8")
    .current_dir(&client_cwd);
    pty.attach(&mut cmd);
    let mut child = Reaped(cmd.spawn().expect("spawn remote client"));

    fixture.wait_for("remote prompt", |_| pty.prompts().then_some(()));
    fixture.enter(&pty, "/help", "Store:");
    fixture.enter(&pty, "/mute 5m", "Muted");
    fixture.enter(&pty, "/unmute", "Unmuted");
    fixture.enter(&pty, "/view --inline doc.md", "Cross-Host Doc");
    fixture.enter(&pty, "RELIMAGE", REPLY);
    fixture.wait_for("inline Kitty graphics from rel.png", |_| {
        let raw = String::from_utf8_lossy(&pty.output.lock().expect("output")).into_owned();
        raw.contains("\x1b_Ga=T").then_some(())
    });
    fixture.enter(&pty, "/rerender", REPLY);
    fixture.enter(&pty, "/diff now", "remote-diff-line");

    let mut keys = pty.keys();
    let _ = keys.write_all(&[4]); // Ctrl-D
    let _ = keys.flush();
    child.stop();

    let kinds = recorded.lock().expect("recorded").clone();
    assert!(
        !kinds.iter().any(|kind| kind == "store"),
        "cross-host session must never send ClientMsg::Store; sent: {kinds:?}"
    );
}

#[test]
fn a_v21_client_is_refused_by_a_v22_serve_and_the_connection_closes() {
    let fixture = Fixture::start();
    let stream = UnixStream::connect(&fixture.socket).expect("connect");
    stream.set_read_timeout(Some(DEADLINE)).expect("timeout");
    let hello = json!({"v": 21, "id": 1, "body": {"type": "hello", "proto": 21}});
    writeln!(&stream, "{hello}").expect("write hello");
    let mut replies = BufReader::new(&stream);
    let mut line = String::new();
    replies.read_line(&mut line).expect("refusal");
    let refusal: Value = serde_json::from_str(&line).expect("frame");
    assert_eq!(refusal["body"]["type"], "error", "{refusal}");
    assert_eq!(
        refusal["body"]["message"],
        format!("Protocol version mismatch: client speaks v21, ralph serve speaks v{VERSION}. Update or restart ralph so both hosts run the same version.")
    );
    line.clear();
    assert_eq!(replies.read_line(&mut line).expect("close"), 0, "{line}");
}

const TOUR_MODEL: &str = "tour-unpriced-model-2026";

fn tour_git(repo: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .expect("git");
    assert!(output.status.success(), "git {args:?}: {:?}", output.stderr);
}

pub(super) fn tour_story() -> Value {
    let card = |title: &str| {
        json!({
            "title": title, "passage": "The release thread needed the new text.",
            "path": "file.txt", "hunk": 1,
            "before": {"first": 1, "last": 1},
            "after": {"first": 1, "last": 1}
        })
    };
    json!({
        "title": "Review release notes before publishing",
        "description": "See which wording reviewers will read before the release goes out.",
        "setup": card("The old text"),
        "middle": [card("One"), card("Two"), card("Three")],
        "conclusion": {
            "card": card("The new text"), "now": "The file is updated.",
            "tests": "unknown", "gap": "No test ran.", "risk": "Low."
        }
    })
}

pub(super) fn tour_fixture(harness: &str, reply: &str) -> Fixture {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().canonicalize().expect("root");
    let config = format!(
        "[chat.claude]\nmodel = 'chat-model'\n[tour]\nharness = '{harness}'\nmodel = '{TOUR_MODEL}'\n[usage]\nledger = '{}'\n[tickets]\nlinear = ['GUZ']\n",
        root.join("ledger.jsonl").display()
    );
    Fixture::prepare(&root, &config);
    let stub = root.join("bin/claude");
    let writer = r#"*) cat >/dev/null; printf '%s\n' "$*" >> "$D/writer.log"
    if [ -e "$D/writer.hold" ]; then sleep 600 & printf '%s %s\n' "$$" "$!" > "$D/writer.tmp"; mv "$D/writer.tmp" "$D/writer.pids"; wait; fi
    cat "$D/writer.jsonl"; exit 0;;"#;
    let original = fs::read_to_string(&stub).expect("stub");
    let start = original.find("*) cat >/dev/null;").expect("one-shot arm");
    let end = start + original[start..].find(";;").expect("arm end") + 2;
    let patched = format!("{}{writer}{}", &original[..start], &original[end..]);
    fs::write(&stub, patched).expect("write stub");
    let tickets = root.join("bin/mcptools");
    fs::write(
        &tickets,
        format!(
            "#!/bin/sh\n: > '{0}/ticket.started'\nwhile [ -e '{0}/ticket.hold' ]; do sleep 0.05; done\nprintf '%s\\n' '{{\"title\":\"Tour ticket\",\"description\":\"Change the file.\"}}'\n",
            root.display()
        ),
    )
    .expect("mcptools");
    fs::set_permissions(&tickets, fs::Permissions::from_mode(0o755)).expect("mode");
    let lines = [
        json!({"type":"assistant","message":{"content":[{"type":"text","text":reply}]}}),
        json!({"type":"result","subtype":"success","is_error":false,"result":reply,"usage":{"input_tokens":100,"output_tokens":20}}),
    ];
    fs::write(
        root.join("writer.jsonl"),
        format!("{}\n{}\n", lines[0], lines[1]),
    )
    .expect("reply");
    let (repo, store) = (root.join("repo"), root.join("store"));
    let record = ralph_core::worker::spawn_record_path(&store, "A");
    fs::create_dir_all(record.parent().expect("parent")).expect("record dir");
    fs::write(
        &record,
        r#"{"ticket":"GUZ-990247","tracker":"linear","at":1}"#,
    )
    .expect("record");
    tour_git(&repo, &["init", "-q", "-b", "main"]);
    tour_git(&repo, &["config", "user.name", "Tour Test"]);
    tour_git(&repo, &["config", "user.email", "tour@example.invalid"]);
    fs::write(repo.join("file.txt"), "base\n").expect("file");
    tour_git(&repo, &["add", "file.txt"]);
    tour_git(&repo, &["commit", "-qm", "base"]);
    let snapshots =
        ralph_server::snapshot::Snapshotter::open(&store, &repo, ralph_core::snapshot::CHAT_OWNER)
            .expect("snapshots");
    snapshots
        .snapshot("refs/ralph/workers/A/turn-0")
        .expect("turn 0");
    fs::write(repo.join("file.txt"), "changed\n").expect("edit");
    snapshots
        .snapshot("refs/ralph/workers/A/turn-1")
        .expect("turn 1");
    Fixture::start_prepared(dir, &[])
}

struct TourCaller(BufReader<UnixStream>);

impl TourCaller {
    fn request(fixture: &Fixture) -> Self {
        let stream = UnixStream::connect(&fixture.socket).expect("connect");
        stream.set_read_timeout(Some(DEADLINE)).expect("timeout");
        let mut caller = Self(BufReader::new(stream));
        caller.send(1, json!({"type": "hello", "proto": VERSION}));
        assert_eq!(caller.read()["type"], "hello");
        caller.send(2, json!({"type": "tour", "thread": null, "worker": "A"}));
        caller
    }

    fn send(&self, id: u64, body: Value) {
        let mut stream = self.0.get_ref();
        writeln!(stream, "{}", json!({"v": VERSION, "id": id, "body": body})).expect("send");
    }

    fn read(&mut self) -> Value {
        loop {
            let mut line = String::new();
            assert!(self.0.read_line(&mut line).expect("frame") > 0, "closed");
            let frame: Value = serde_json::from_str(&line).expect("frame");
            if frame["id"] != 0 {
                return frame["body"].clone();
            }
        }
    }

    fn finish(&mut self) -> Vec<Value> {
        let mut frames = Vec::new();
        loop {
            let frame = self.read();
            let last = !matches!(
                frame["type"].as_str(),
                Some("notice" | "tour_started" | "blob_chunk")
            );
            frames.push(frame);
            if last {
                return frames;
            }
        }
    }
}

pub(super) fn writer_calls(fixture: &Fixture) -> usize {
    fixture.read("writer.log").lines().count()
}

pub(super) fn held_writer_pids(fixture: &Fixture) -> Vec<i32> {
    fixture.wait_for("the held writer", |f| {
        let pids: Vec<i32> = f
            .read("writer.pids")
            .split_whitespace()
            .filter_map(|pid| pid.parse().ok())
            .collect();
        (pids.len() == 2).then_some(pids)
    })
}

fn held_writer() -> (Fixture, TourCaller, Vec<i32>) {
    let fixture = tour_fixture("claude", &tour_story().to_string());
    fs::write(fixture.root().join("writer.hold"), "").expect("hold");
    let caller = TourCaller::request(&fixture);
    let pids = held_writer_pids(&fixture);
    (fixture, caller, pids)
}

fn alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

fn writer_stops(fixture: &Fixture, pids: &[i32]) {
    fixture.wait_for("the writer and its child to stop", |_| {
        pids.iter().all(|pid| !alive(*pid)).then_some(())
    });
    sleep(Duration::from_millis(500));
    assert_eq!(writer_calls(fixture), 1, "the tour was issued again");
}

#[test]
fn serve_config_wins_and_bills_once() {
    let fixture = tour_fixture("claude", &tour_story().to_string());
    let frames = TourCaller::request(&fixture).finish();
    assert_eq!(
        frames.last().expect("reply")["type"],
        "tour_done",
        "{frames:?}"
    );
    assert_eq!(frames[0]["harness"], "claude");
    assert_eq!(frames[0]["model"], TOUR_MODEL);
    let calls = fixture.read("writer.log");
    assert_eq!(calls.lines().count(), 1, "{calls}");
    assert!(calls.contains(&format!("--model {TOUR_MODEL}")), "{calls}");
    let ledger = fixture.read("ledger.jsonl");
    assert_eq!(ledger.lines().count(), 1, "{ledger}");
    assert!(ledger.contains(TOUR_MODEL), "{ledger}");
}

#[test]
fn started_precedes_chunks_and_unpriced_done() {
    let fixture = tour_fixture("claude", &tour_story().to_string());
    let frames = TourCaller::request(&fixture).finish();
    let kinds: Vec<_> = frames
        .iter()
        .filter_map(|frame| frame["type"].as_str())
        .collect();
    let chunks = kinds.len().saturating_sub(2);
    assert!(chunks > 0, "{frames:?}");
    assert_eq!(kinds[0], "tour_started");
    assert!(kinds[1..=chunks].iter().all(|kind| *kind == "blob_chunk"));
    let done = &frames[chunks + 1];
    assert_eq!(done["type"], "tour_done");
    assert_eq!(
        done["usage"],
        format!("claude · {TOUR_MODEL} · 100 in · 20 out · no price")
    );
    let bundle: String = frames[1..=chunks]
        .iter()
        .map(|frame| {
            let decoded: ralph_server::chat::serve_proto::ServerMsg =
                serde_json::from_value(frame.clone()).expect("chunk");
            let ralph_server::chat::serve_proto::ServerMsg::BlobChunk(
                ralph_core::serve_remote::BlobChunk::Utf8(text),
            ) = decoded
            else {
                panic!("a tour chunk must be text: {frame}");
            };
            text
        })
        .collect();
    let checked = ralph_core::tour::CheckedBundle::decode(&bundle).expect("bundle");
    let checked: Value = serde_json::from_str(&checked.encode()).expect("json");
    let mut expected = tour_story();
    card_quotes(&mut expected["setup"]);
    for card in expected["middle"].as_array_mut().unwrap() {
        card_quotes(card);
    }
    card_quotes(&mut expected["conclusion"]["card"]);
    assert_eq!(checked["story"], expected);
}

fn card_quotes(card: &mut Value) {
    card["before"] = json!({"first": 1, "lines": ["base\n"]});
    card["after"] = json!({"first": 1, "lines": ["changed\n"]});
}

#[test]
fn remote_failure_preserves_writer_and_usage() {
    let fixture = tour_fixture("claude", "not a story");
    let frames = TourCaller::request(&fixture).finish();
    let failed = frames.last().expect("reply");
    assert_eq!(failed["type"], "tour_stopped", "{frames:?}");
    assert_eq!(failed["ending"], "failed");
    assert_eq!(
        failed["usage"],
        format!("claude · {TOUR_MODEL} · 100 in · 20 out · no price")
    );
    let message = failed["message"].as_str().expect("message");
    assert!(message.contains("Tour from claude failed"), "{message}");
    assert!(message.ends_with("A charge may apply."), "{message}");
    assert!(frames.iter().all(|frame| frame["type"] != "blob_chunk"));
    assert_eq!(writer_calls(&fixture), 1);
}

#[test]
fn no_slot_returns_without_launch() {
    let fixture = tour_fixture("opencode", &tour_story().to_string());
    let frames = TourCaller::request(&fixture).finish();
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(frames[0]["type"], "tour_stopped", "{frames:?}");
    assert_eq!(frames[0]["ending"], "failed");
    assert_eq!(frames[0]["usage"], Value::Null);
    let message = frames[0]["message"].as_str().expect("message");
    assert!(
        message.contains("opencode cannot write tours yet"),
        "{message}"
    );
    assert!(!message.contains("charge"), "{message}");
    assert_eq!(writer_calls(&fixture), 0);
    assert_eq!(fixture.read("ledger.jsonl"), "");
}

#[test]
fn client_disconnect_stops_the_writer_and_its_child() {
    let (fixture, caller, pids) = held_writer();
    drop(caller);
    writer_stops(&fixture, &pids);
    fixture.frame(json!({"type": "status", "thread": null}));
    assert_eq!(
        writer_calls(&fixture),
        1,
        "a new connection resent the tour"
    );
}

#[test]
fn client_ctrl_c_stops_the_writer_and_keeps_the_connection() {
    let (fixture, mut caller, pids) = held_writer();
    caller.send(3, json!({"type": "hold_end"}));
    let frames = caller.finish();
    let failed = frames.last().expect("reply");
    assert_eq!(failed["type"], "tour_stopped", "{frames:?}");
    assert_eq!(failed["ending"], "cancelled_after_writer");
    assert!(failed["usage"].is_string(), "{failed}");
    writer_stops(&fixture, &pids);
    caller.send(4, json!({"type": "status", "thread": null}));
    assert_eq!(caller.read()["type"], "status");
}

#[test]
fn client_ctrl_c_before_the_writer_never_launches_it() {
    let fixture = tour_fixture("claude", &tour_story().to_string());
    let hold = fixture.root().join("ticket.hold");
    fs::write(&hold, "").expect("hold");
    let mut caller = TourCaller::request(&fixture);
    fixture.wait_for("the held ticket", |f| {
        f.root().join("ticket.started").exists().then_some(())
    });
    caller.send(3, json!({"type": "hold_end"}));
    sleep(Duration::from_millis(500));
    fs::remove_file(&hold).expect("release");
    let frames = caller.finish();
    assert_eq!(
        frames,
        [json!({"type": "tour_stopped", "ending": "cancelled_before_writer"})]
    );
    assert_eq!(writer_calls(&fixture), 0);
    assert_eq!(fixture.read("ledger.jsonl"), "");
}

#[test]
fn serve_shutdown_stops_the_writer_and_its_child() {
    let (mut fixture, mut caller, pids) = held_writer();
    let serve = i32::try_from(fixture.serve.0.id()).expect("pid");
    assert_eq!(unsafe { libc::kill(serve, libc::SIGTERM) }, 0);
    let frames = caller.finish();
    let failed = frames.last().expect("reply");
    assert_eq!(failed["type"], "tour_stopped", "{frames:?}");
    assert_eq!(failed["ending"], "cancelled_after_writer");
    writer_stops(&fixture, &pids);
    let end = Instant::now() + DEADLINE;
    while matches!(fixture.serve.0.try_wait(), Ok(None)) {
        assert!(Instant::now() < end, "serve did not exit");
        sleep(POLL);
    }
}
