use super::*;

#[test]
fn startup_log_has_protocol_pid_and_full_discovery() {
    for mode in ["", "events", "frames"] {
        let dir = tempfile::tempdir().unwrap();
        Fixture::prepare(dir.path(), "");
        let extra = if mode.is_empty() {
            vec!["--listen", "127.0.0.1:0"]
        } else {
            vec!["--listen", "127.0.0.1:0", "--log", mode]
        };
        let f = Fixture::start_prepared(dir, &extra);
        let text = f.wait_for("tcp discovery", |f| {
            let t = f.read("serve.err");
            (t.contains("--print-url") && t.contains("listening on ")).then_some(t)
        });
        assert!(text.contains(&format!("v{VERSION}")));
        assert!(text.contains(&format!("pid {}", f.serve.0.id())));
        assert!(text.contains(&format!("listening on {}\n", f.socket.display())));
        assert!(text.contains("also on ralph://127.0.0.1:"));
        assert!(text.contains("/?token=…\n"));
        assert!(!text.contains('\u{1b}'));
        assert_eq!(f.read("serve.out"), "");
    }
}

#[test]
fn failed_stderr_still_serves_requests_and_quiet_has_no_header() {
    for fail in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        Fixture::prepare(root, "");
        let store = root.join("store");
        let args = ["serve", "--store", store.to_str().unwrap()];
        let path = command(root, &args).arg("--print-socket").output().unwrap();
        assert!(path.status.success());
        assert!(path.stderr.is_empty());
        let socket = PathBuf::from(String::from_utf8(path.stdout).unwrap().trim());
        let mut serve = command(root, &args);
        serve.stdout(File::create(root.join("serve.out")).unwrap());
        if fail {
            let (reader, writer) = UnixStream::pair().unwrap();
            drop(reader);
            let fd: OwnedFd = writer.into();
            serve.stderr(Stdio::from(fd));
        } else {
            serve
                .args(["--log", "quiet"])
                .stderr(File::create(root.join("serve.err")).unwrap());
        }
        let child = Reaped(serve.spawn().unwrap());
        wait_until("bound socket", root, || socket.exists().then_some(()));
        let f = Fixture {
            dir,
            serve: child,
            socket,
            connect: None,
        };
        for _ in 0..2 {
            assert_eq!(f.frame(json!({"type": "ping", "token": 7}))["type"], "pong");
        }
        assert_eq!(f.read("serve.out"), "");
        if !fail {
            let text = f.read("serve.err");
            let (at, body) = text.split_once(' ').expect("one timestamped row");
            let time = chrono::NaiveTime::parse_from_str(at, "%H:%M:%S").expect("time");
            assert_eq!(at, time.format("%H:%M:%S").to_string());
            assert_eq!(
                body,
                " !  main      config chat: MCP server \"mcptools\" not found in ~/.claude.json; continuing without it\n"
            );
        }
    }
}

#[test]
fn log_modes_keep_socket_and_token_utilities_on_stdout() {
    let dir = tempfile::tempdir().unwrap();
    Fixture::prepare(dir.path(), "");
    let root = dir.path();
    let store = root.join("store");
    for mode in ["quiet", "events", "frames"] {
        for utility in ["--print-socket", "--print-url", "--rotate-token"] {
            let output = command(
                root,
                &[
                    "serve",
                    "--store",
                    store.to_str().unwrap(),
                    "--listen",
                    "127.0.0.1:7419",
                    "--log",
                    mode,
                    utility,
                ],
            )
            .output()
            .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(output.stderr.is_empty());
            let text = String::from_utf8(output.stdout).unwrap();
            assert!(!text.contains("ralph serve"));
            assert!(!text.contains('\u{1b}'));
            assert_eq!(text.trim().is_empty(), utility == "--rotate-token");
        }
    }
}

#[test]
fn failed_stderr_preserves_command_failure_status() {
    let dir = tempfile::tempdir().unwrap();
    Fixture::prepare(dir.path(), "");
    let (reader, writer) = UnixStream::pair().unwrap();
    drop(reader);
    let fd: OwnedFd = writer.into();
    let status = command(dir.path(), &["serve", "--store", "store", "--print-url"])
        .stderr(Stdio::from(fd))
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(1));
}

#[test]
fn missing_mcp_warning_is_one_scoped_config_row_without_raw_lines() {
    let f = Fixture::start_with("[chat]\nmcp_servers = ['missing-log-test']\n");
    assert_eq!(f.frame(json!({"type": "ping", "token": 9}))["type"], "pong");
    let expected =
        "chat: MCP server \"missing-log-test\" not found in ~/.claude.json; continuing without it";
    let text = f.read("serve.err");
    let matching: Vec<_> = text
        .lines()
        .filter(|line| line.contains(expected))
        .collect();
    assert_eq!(matching.len(), 1, "{text}");
    let (at, detail) = matching[0]
        .split_once("  !  main      config ")
        .expect("scoped Config row");
    chrono::NaiveTime::parse_from_str(at, "%H:%M:%S").expect("local timestamp");
    assert_eq!(detail, expected);
    assert!(!text
        .lines()
        .any(|line| line.starts_with("Warning:") || line == expected));
}

#[test]
fn a_boxed_notice_under_serve_is_a_log_line() {
    let dir = tempfile::tempdir().unwrap();
    Fixture::prepare(dir.path(), "[workers]\nshell = \"none\"\n");
    let root = dir.path().canonicalize().unwrap();
    let store = root.join("store");
    fs::create_dir_all(store.join("claude-session")).unwrap();
    fs::create_dir_all(store.join("inbox")).unwrap();
    let session = json!({
        "session_id": "s1", "cwd": root.join("repo"),
        "inbox": store.join("inbox"), "store": store
    });
    fs::write(store.join("claude-session/w1"), session.to_string()).unwrap();
    let f = Fixture::start_prepared(dir, &[]);
    let expected = "claude session w1 resumed";
    let text = f.wait_for("resume notice", |f| {
        let text = f.read("serve.err");
        text.contains(expected).then_some(text)
    });
    let matching: Vec<_> = text
        .lines()
        .filter(|line| line.contains(expected))
        .collect();
    assert_eq!(matching.len(), 1, "{text}");
    let (at, detail) = matching[0]
        .split_once("  ●  main      ")
        .unwrap_or_else(|| panic!("unscoped info row: {}", matching[0]));
    let time = chrono::NaiveTime::parse_from_str(at, "%H:%M:%S").expect("local timestamp");
    assert_eq!(at, time.format("%H:%M:%S").to_string());
    assert!(detail.ends_with(expected));
}

#[test]
fn disabled_nap_is_one_scoped_config_row() {
    let mut f = Fixture::start_with("[nap]\nharness = 'opencode'\n");
    let note = "nap.harness opencode has no one-shot pass; nap is off";
    assert!(!f.client(&[]).contains(note));
    f.serve.stop();
    let text = f.read("serve.err");
    let matching: Vec<_> = text.lines().filter(|line| line.contains(note)).collect();
    assert_eq!(matching.len(), 1, "{text}");
    let (at, detail) = matching[0]
        .split_once("  !  main      config ")
        .expect("scoped Config row");
    chrono::NaiveTime::parse_from_str(at, "%H:%M:%S").expect("local timestamp");
    assert_eq!(detail, note);
    assert!(!f.read("serve.out").contains(note));
}

#[test]
fn startup_and_graceful_shutdown_log_lifecycle_once_in_order() {
    let mut f = Fixture::start();
    assert_eq!(f.frame(json!({"type": "ping", "token": 7}))["type"], "pong");
    f.serve.stop();
    let text = f.read("serve.err");
    let expected = [
        "●  main      opened",
        "●  serve     draining 1 session",
        "●  main      closed",
        "●  serve     stopped",
    ];
    let mut previous = 0;
    for body in expected {
        let rows: Vec<_> = text.match_indices(body).map(|(at, _)| at).collect();
        assert_eq!(rows.len(), 1, "{body}: {text}");
        assert!(rows[0] >= previous, "{text}");
        previous = rows[0] + body.len();
    }
}

#[test]
fn tcp_admission_and_refusal_are_scoped_without_raw_duplicates() {
    use ralph_core::serve_access::{auth_line, ServeToken};
    use std::net::{SocketAddr, TcpStream};

    let dir = tempfile::tempdir().unwrap();
    Fixture::prepare(dir.path(), "");
    let mut f = Fixture::start_prepared(dir, &["--listen", "127.0.0.1:0"]);
    let addr: SocketAddr = f.wait_for("tcp discovery", |f| {
        f.read("serve.err")
            .lines()
            .find_map(|line| line.split_once("also on ralph://"))
            .and_then(|(_, rest)| rest.split_once("/?token=…"))
            .and_then(|(addr, _)| addr.parse().ok())
    });
    let boundary = f.read("serve.err").len();
    let token = fs::read_to_string(f.socket_dir().with_extension("token")).unwrap();
    let mut admitted = TcpStream::connect(addr).unwrap();
    let admitted_addr = admitted.local_addr().unwrap();
    let auth = auth_line(&ServeToken::parse(token.trim()).unwrap());
    admitted.write_all(auth.as_bytes()).unwrap();
    f.wait_for("tcp admission", |f| {
        f.read("serve.err")
            .contains(&format!("●  serve     admitted {admitted_addr}"))
            .then_some(())
    });
    let mut refused = TcpStream::connect(addr).unwrap();
    refused.set_read_timeout(Some(DEADLINE)).unwrap();
    let refused_addr = refused.local_addr().unwrap();
    refused.write_all(b"invalid authentication\n").unwrap();
    let mut reply = String::new();
    BufReader::new(refused).read_line(&mut reply).unwrap();
    assert!(reply.contains("token refused"), "{reply}");
    drop(admitted);
    f.serve.stop();
    let text = f.read("serve.err");
    let rows = &text[boundary..];
    let admitted_row = format!("●  serve     admitted {admitted_addr}");
    let refused_row = format!("!  serve     refused {refused_addr}: malformed authentication");
    assert_eq!(rows.matches(&admitted_row).count(), 1, "{rows}");
    assert_eq!(rows.matches(&refused_row).count(), 1, "{rows}");
    assert_eq!(
        rows.matches(&admitted_addr.to_string()).count(),
        1,
        "{rows}"
    );
    assert_eq!(rows.matches(&refused_addr.to_string()).count(), 1, "{rows}");
    assert!(!text.contains(token.trim()));
}

#[test]
fn request_names_are_visible_only_in_frames_and_payload_stays_private() {
    for mode in ["events", "frames"] {
        let dir = tempfile::tempdir().unwrap();
        Fixture::prepare(dir.path(), "");
        let f = Fixture::start_prepared(dir, &["--log", mode]);
        let prompt = "privacy-界-🙂";
        f.frame(json!({"type": "send", "target": "attached", "text": prompt}));
        let text = f.read("serve.err");
        let requests: Vec<_> = text
            .lines()
            .filter(|line| line.contains(" request "))
            .collect();
        if mode == "frames" {
            assert_eq!(
                requests
                    .iter()
                    .filter(|line| line.ends_with(" request hello"))
                    .count(),
                1
            );
            assert_eq!(
                requests
                    .iter()
                    .filter(|line| line.ends_with(" request send"))
                    .count(),
                1
            );
        } else {
            assert!(requests.is_empty());
        }
        assert!(!text.contains(prompt));
        assert!(!text.contains("\"text\":"));
        assert!(text.contains(&format!("{} characters", prompt.chars().count())));
        assert!(!text.contains('\u{1b}'));
    }
}

#[test]
fn cancelled_turn_logs_its_ending_without_private_content() {
    let mut f = Fixture::start();
    let prompt = "HALFWAY HOLDTURN PRIVATE-PROMPT-K7";
    std::thread::scope(|scope| {
        let turn =
            scope.spawn(|| f.frame(json!({"type": "send", "target": "attached", "text": prompt})));
        f.wait_for("turn start", |f| {
            f.read("turns.log").contains(prompt).then_some(())
        });
        f.frame(json!({"type": "cancel", "thread": null}));
        assert_eq!(turn.join().unwrap(), json!({"type": "unanswered"}));
    });
    f.serve.stop();
    let text = f.read("serve.err");
    assert!(!text.contains(prompt));
    assert!(!text.contains("HALFREPLY-ZK9Q"));
    let endings: Vec<_> = text
        .lines()
        .filter(|line| line.contains("main      cancelled ·"))
        .collect();
    assert_eq!(endings.len(), 1);
    assert!(endings[0].contains("main      cancelled ·"));
    assert!(endings[0]
        .split("main      cancelled ·")
        .nth(1)
        .unwrap()
        .chars()
        .any(|c| c.is_ascii_digit()));
}

#[test]
fn failed_turn_has_private_ending() {
    check_private_ending(true, "failed");
}

#[test]
fn empty_turn_has_private_ending() {
    check_private_ending(false, "no reply");
}

fn check_private_ending(is_error: bool, ending: &str) {
    let dir = tempfile::tempdir().expect("create temporary directory");
    Fixture::prepare(dir.path(), "");
    let stub = format!(
        r##"#!/bin/sh
case " $* " in *" --version "*) printf '%s\n' '2.1.0 (Claude Code)'; exit 0;; esac
while IFS= read -r line; do
  case "$line" in *'"type":"user"'*)
    printf '%s\n' 'PRIVATE-BACKEND-ERROR-K7' >&2
    printf '%s\n' '{{"type":"result","subtype":"success","is_error":{is_error},"total_cost_usd":0}}';;
  esac
done
"##
    );
    fs::write(dir.path().join("bin/claude"), stub).expect("write Claude stub");
    let mut f = Fixture::start_prepared(dir, &[]);
    let prompt = "PRIVATE-PROMPT-K7";
    f.frame(json!({"type": "send", "target": "attached", "text": prompt}));
    f.serve.stop();
    let text = f.read("serve.err");
    assert!(!text.contains(prompt));
    assert!(!text.contains("PRIVATE-BACKEND-ERROR-K7"));
    assert!(!text.contains("chat turn failed"));
    let rows: Vec<_> = text
        .lines()
        .filter(|line| line.contains(&format!("main      {ending} ·")))
        .collect();
    assert_eq!(rows.len(), 1);
    let expected = format!("main      {ending} ·");
    let duration = rows[0].split_once(&expected).expect("turn ending").1;
    assert!(duration.chars().any(|c| c.is_ascii_digit()));
}

struct LogWire {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
}

impl LogWire {
    fn connect(f: &Fixture) -> (Self, Value) {
        let stream = UnixStream::connect(&f.socket).expect("connect to serve socket");
        stream
            .set_read_timeout(Some(DEADLINE))
            .expect("set read timeout");
        let reader = BufReader::new(stream.try_clone().expect("clone socket stream"));
        let mut wire = Self { stream, reader };
        wire.send(1, json!({"type": "hello", "proto": VERSION}));
        let hello = wire.until("hello");
        (wire, hello)
    }

    fn send(&mut self, id: u64, body: Value) {
        writeln!(
            self.stream,
            "{}",
            json!({"v": VERSION, "id": id, "body": body})
        )
        .expect("write log frame");
    }

    fn until(&mut self, kind: &str) -> Value {
        loop {
            let mut line = String::new();
            assert_ne!(self.reader.read_line(&mut line).expect("read log frame"), 0);
            let frame: Value = serde_json::from_str(&line).expect("parse log frame");
            if frame["body"]["type"] == kind {
                return frame["body"].clone();
            }
        }
    }
}

#[test]
fn frames_log_nested_requests_and_replay_without_payload_or_duplicate_turns() {
    for mode in ["events", "frames"] {
        let dir = tempfile::tempdir().unwrap();
        Fixture::prepare(dir.path(), "");
        let mut f = Fixture::start_prepared(dir, &["--log", mode]);
        let (mut first, _) = LogWire::connect(&f);
        first.send(
            40,
            json!({"type": "send", "target": "attached", "text": "HOLDTURN private-prompt-zq"}),
        );
        f.wait_for("turn started", |f| {
            f.read("turns.log").contains("HOLDTURN").then_some(())
        });
        let refused =
            f.frame(json!({"type": "send", "target": "attached", "text": "busy-private-zq"}));
        assert_eq!(refused["type"], "error");
        drop(first);
        f.propose("p1");
        let (mut back, hello) = LogWire::connect(&f);
        back.send(
            42,
            json!({"type": "replay", "serve_id": hello["serve_id"], "after": 0}),
        );
        back.until("replay_end");
        back.send(41, json!({"type": "watch", "thread": null, "mode": {"rebind": {"request": 40, "from": 0}}}));
        back.until("watching");
        fs::write(f.root().join("release"), "").unwrap();
        back.until("ask");
        back.send(41, json!({"type": "reply", "answer": {"line": "n"}}));
        back.until("turn_done");
        drop(back);
        f.serve.stop();
        let text = f.read("serve.err");
        let requests: Vec<_> = text
            .lines()
            .filter(|line| line.contains(" request "))
            .collect();
        for name in ["hello", "send", "replay", "watch", "reply"] {
            let count = requests
                .iter()
                .filter(|line| line.ends_with(&format!(" request {name}")))
                .count();
            assert_eq!(
                count,
                if mode == "frames" {
                    if name == "hello" {
                        3
                    } else if name == "send" {
                        2
                    } else {
                        1
                    }
                } else {
                    0
                }
            );
        }
        assert_eq!(text.matches("turn rejected").count(), 1);
        assert_eq!(text.matches("▶  main      ").count(), 1);
        assert_eq!(text.matches("✓  main      replied ·").count(), 1);
        for secret in [
            "private-prompt-zq",
            "busy-private-zq",
            "\"answer\"",
            "\"text\"",
        ] {
            assert!(!text.contains(secret));
        }
    }
}

#[test]
fn terminal_logs_clipped_unicode_prompt_with_or_without_color() {
    for no_color in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        Fixture::prepare(dir.path(), "");
        let root = dir.path();
        let store = root.join("store");
        let output = command(
            root,
            &[
                "serve",
                "--store",
                store.to_str().unwrap(),
                "--print-socket",
            ],
        )
        .output()
        .unwrap();
        assert!(output.status.success());
        let socket = PathBuf::from(String::from_utf8(output.stdout).unwrap().trim());
        let pty = Pty::open();
        let mut serve = command(root, &["serve", "--store", store.to_str().unwrap()]);
        serve.stdout(File::create(root.join("serve.out")).unwrap());
        serve.stderr(pty.slave());
        if no_color {
            serve.env("NO_COLOR", "1");
        }
        let child = Reaped(serve.spawn().unwrap());
        wait_until("serve to listen", root, || socket.exists().then_some(()));
        let mut f = Fixture {
            dir,
            serve: child,
            socket,
            connect: None,
        };
        let prompt = format!("visible-界-🙂-{}-PRIVATE-TAIL-ZK9Q", "a".repeat(500));
        f.frame(json!({"type": "send", "target": "attached", "text": prompt}));
        f.serve.stop();
        let end = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end {
            if String::from_utf8_lossy(&pty.output.lock().unwrap()).contains("serve     stopped") {
                break;
            }
            sleep(POLL);
        }
        let bytes = pty.output.lock().unwrap().clone();
        let text = String::from_utf8_lossy(&bytes);
        let row = text.lines().find(|line| line.contains("visible-界-🙂-"));
        assert!(row.is_some());
        assert!(row.unwrap().contains('…'));
        assert!(!text.contains("PRIVATE-TAIL-ZK9Q"));
        if no_color {
            assert!(!text.contains('\u{1b}'));
        }
        assert!(!f.read("serve.out").contains("visible-界-🙂-"));
    }
}

fn connection_failure_row(alter_token: impl FnOnce(&Path)) -> (String, PathBuf) {
    use std::net::{SocketAddr, TcpStream};

    let dir = tempfile::tempdir().expect("create temporary directory");
    Fixture::prepare(dir.path(), "");
    let f = Fixture::start_prepared(dir, &["--listen", "127.0.0.1:0"]);
    let addr: SocketAddr = f.wait_for("tcp discovery", |f| {
        f.read("serve.err")
            .lines()
            .find_map(|line| line.split_once("also on ralph://"))
            .and_then(|(_, rest)| rest.split_once("/?token=…"))
            .and_then(|(addr, _)| addr.parse().ok())
    });
    let token_file = f.socket_dir().with_extension("token");
    alter_token(&token_file);
    let mut stream = TcpStream::connect(addr).expect("connect to TCP listener");
    stream
        .write_all(b"invalid authentication\n")
        .expect("write invalid authentication");
    let text = f.wait_for("connection failure", |f| {
        let text = f.read("serve.err");
        text.contains("serve     failed connection").then_some(text)
    });
    let row = text
        .lines()
        .find(|line| line.contains("serve     failed connection"))
        .expect("find connection failure row");
    (row.to_owned(), token_file)
}

#[test]
fn connection_failure_missing_token_reports_os_code() {
    let (row, token_file) = connection_failure_row(|path| fs::remove_file(path).unwrap());
    assert!(
        row.ends_with(&format!(
            "failed connection: NotFound (os code {})",
            libc::ENOENT
        )),
        "{row}"
    );
    assert!(!row.contains(&token_file.display().to_string()));
}

#[test]
fn connection_failure_invalid_token_reports_no_os_code() {
    let (row, token_file) =
        connection_failure_row(|path| fs::write(path, "invalid token text").unwrap());
    assert!(
        row.ends_with("failed connection: InvalidData (no OS code)"),
        "{row}"
    );
    assert!(!row.contains(&token_file.display().to_string()));
    assert!(!row.contains("a serve token is 64 lowercase hex characters"));
}

#[test]
fn fresh_worker_events_are_logged_once_across_standing_and_replay() {
    let mut f = Fixture::start();
    let (_client, pty) = f.attach();
    let (mut wire, hello) = LogWire::connect(&f);
    f.report(&f.store(), "w1", "PRIVATE-REPORT-ZQ");
    f.shows(&pty, "1 unread");
    f.block("w2", "PRIVATE-REQUEST-ZQ");
    f.shows(&pty, "Permission (w2 · Bash): ls");
    for id in 2..5 {
        wire.send(id, json!({"type": "standing"}));
        wire.until("standing");
    }
    wire.send(
        5,
        json!({"type": "replay", "serve_id": hello["serve_id"], "after": 0}),
    );
    wire.until("replay_end");
    fs::remove_file(f.store().join("blocked/w2")).unwrap();
    f.shows(&pty, "w2 permission settled");
    for id in 6..9 {
        wire.send(id, json!({"type": "standing"}));
        wire.until("standing");
    }
    drop(wire);
    f.serve.stop();
    let text = f.read("serve.err");
    for row in ["reported w1 done 1 unread", "blocked w2 Bash", "settled w2"] {
        assert_eq!(text.matches(row).count(), 1, "{row}: {text}");
    }
    assert!(!text.contains("PRIVATE-REPORT-ZQ"));
    assert!(!text.contains("PRIVATE-REQUEST-ZQ"));
}

#[test]
fn startup_log_prints_full_store_path_once() {
    let dir = tempfile::tempdir().unwrap();
    Fixture::prepare(dir.path(), "");
    let canonical = fs::canonicalize(dir.path().join("store")).unwrap();
    let f = Fixture::start_prepared(dir, &[]);
    let text = f.wait_for("listening row", |f| {
        let t = f.read("serve.err");
        t.contains("listening on ").then_some(t)
    });
    let expected = format!("●  serve     store {}\n", canonical.display());
    assert_eq!(text.matches(&expected).count(), 1, "serve.err:\n{text}");
}

#[test]
fn default_store_works_and_refuses_home_and_env_without_creating() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    Fixture::prepare(root, "");
    let repo = root.join("repo");
    let home = root.join("home");
    let default_store = repo.join(".ralph");
    let home_store = home.join(".ralph");
    let explicit_store = root.join("store");
    let explicit_arg = explicit_store.to_str().unwrap();

    let printed = command(root, &["serve", "--print-socket"])
        .output()
        .unwrap();
    assert!(
        printed.status.success(),
        "{}",
        String::from_utf8_lossy(&printed.stderr)
    );
    assert!(printed.stderr.is_empty());
    assert!(!default_store.exists());
    let explicit_printed = command(root, &["serve", "--store", ".ralph", "--print-socket"])
        .output()
        .unwrap();
    assert_eq!(printed.stdout, explicit_printed.stdout);
    let expected_socket = PathBuf::from(String::from_utf8(printed.stdout).unwrap().trim());

    for args in [
        &["serve"][..],
        &["serve", "--print-socket"][..],
        &["serve", "--listen", "127.0.0.1:7419", "--print-url"][..],
        &["serve", "--rotate-token"][..],
    ] {
        let out = command(root, args).current_dir(&home).output().unwrap();
        assert!(!out.status.success(), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("--store"), "{args:?}: {err}");
        assert!(!err.contains("RALPH_CHAT_STORE"), "{args:?}: {err}");
        assert!(!home_store.exists(), "{args:?} created home store");

        let env_out = command(root, args)
            .env("RALPH_CHAT_STORE", "/tmp/other")
            .output()
            .unwrap();
        assert!(!env_out.status.success(), "{args:?}");
        let env_err = String::from_utf8_lossy(&env_out.stderr);
        assert!(env_err.contains("RALPH_CHAT_STORE"), "{args:?}: {env_err}");
        assert!(!default_store.exists(), "{args:?} created default store");
    }

    let start_with_env = command(root, &["serve", "--store", explicit_arg])
        .env("RALPH_CHAT_STORE", "/tmp/other")
        .output()
        .unwrap();
    assert!(!start_with_env.status.success());
    assert!(String::from_utf8_lossy(&start_with_env.stderr).contains("RALPH_CHAT_STORE"));

    for util in [
        &["serve", "--store", explicit_arg, "--print-socket"][..],
        &[
            "serve",
            "--store",
            explicit_arg,
            "--listen",
            "127.0.0.1:7419",
            "--print-url",
        ][..],
        &["serve", "--store", explicit_arg, "--rotate-token"][..],
    ] {
        let out = command(root, util)
            .env("RALPH_CHAT_STORE", "/tmp/other")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{util:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.stderr.is_empty(), "{util:?}");
    }

    let _serve = Reaped(
        command(root, &["serve"])
            .stdout(File::create(root.join("serve.out")).unwrap())
            .stderr(File::create(root.join("serve.err")).unwrap())
            .spawn()
            .unwrap(),
    );
    let socket = wait_until("serve to listen", root, || {
        listening_path(&read(root, "serve.err"))
    });
    assert_eq!(socket, expected_socket);
    assert!(default_store.is_dir());
    let text = read(root, "serve.err");
    let canonical = fs::canonicalize(&default_store).unwrap();
    let expected_row = format!("●  serve     store {}\n", canonical.display());
    assert_eq!(text.matches(&expected_row).count(), 1, "serve.err:\n{text}");
    assert_eq!(read(root, "serve.out"), "");
}

mod scan {
    use super::*;
    use std::net::Shutdown;

    fn claim(wire: &mut LogWire, role: &str, pane: u64) {
        wire.send(
            2,
            json!({"type":"claim","seat":{"id":"calm-otter","role":role},"pane":pane}),
        );
        wire.until("done");
    }

    fn finish(mut wire: LogWire) {
        wire.stream
            .shutdown(Shutdown::Write)
            .expect("close client write side");
        wire.reader
            .read_to_end(&mut Vec::new())
            .expect("read until serve closes");
    }

    #[test]
    fn review_2263_duplicate_prompt_seat_is_refused() {
        let f = Fixture::start();
        let (mut first, _) = LogWire::connect(&f);
        claim(&mut first, "prompt", 42);
        let (mut second, _) = LogWire::connect(&f);
        second.send(
            2,
            json!({"type":"claim","seat":{"id":"calm-otter","role":"prompt"},"pane":43}),
        );
        second.until("error");
        let text = f.read("serve.err");
        assert!(
            text.contains("!  client 2  refused · pair already in use"),
            "{text}"
        );
    }

    #[test]
    fn joined_once() {
        let f = Fixture::start();
        for (role, pane) in [("prompt", 42), ("output", 43)] {
            let (mut wire, _) = LogWire::connect(&f);
            claim(&mut wire, role, pane);
            finish(wire);
        }
        let text = f.read("serve.err");
        assert_eq!(text.matches("joined").count(), 2, "{text}");
        assert_eq!(text.matches("joined · prompt").count(), 1, "{text}");
        assert_eq!(text.matches("joined · output").count(), 1, "{text}");
        assert!(!text.contains("paired"));
    }

    #[test]
    fn brief_local() {
        for mode in ["events", "frames"] {
            let dir = tempfile::tempdir().unwrap();
            Fixture::prepare(dir.path(), "");
            let f = Fixture::start_prepared(dir, &["--log", mode]);
            finish(LogWire::connect(&f).0);
            let text = f.read("serve.err");
            assert_eq!(text.contains("joined"), mode == "frames", "{text}");
            assert_eq!(text.contains("left"), mode == "frames", "{text}");
            let (mut active, _) = LogWire::connect(&f);
            active.send(2, json!({"type":"status","thread":null}));
            active.until("status");
            finish(active);
            assert_eq!(
                f.read("serve.err").matches("joined").count(),
                if mode == "frames" { 2 } else { 1 }
            );
        }
    }

    #[test]
    fn returning_pane() {
        let f = Fixture::start();
        for _ in 0..2 {
            let (mut wire, _) = LogWire::connect(&f);
            claim(&mut wire, "prompt", 42);
            finish(wire);
        }
        let text = f.read("serve.err");
        assert_eq!(text.matches("reconnected · prompt").count(), 1, "{text}");
        assert_eq!(text.matches("joined").count(), 1, "{text}");
    }

    #[test]
    fn cut_once() {
        let f = Fixture::start();
        let (mut wire, _) = LogWire::connect(&f);
        claim(&mut wire, "output", 43);
        wire.send(
            3,
            json!({"type":"send","target":"attached","text":"HOLDTURN"}),
        );
        f.turns_hold("HOLDTURN");
        drop(wire);
        f.release();
        f.wait_for("disconnect", |f| {
            let t = f.read("serve.err");
            (t.contains("cut") || t.contains("failed connection")).then_some(())
        });
        let text = f.read("serve.err");
        assert_eq!(text.matches("cut").count(), 1, "{text}");
        assert!(
            text.contains("!  client 1  cut · output calm-otter · client gone"),
            "{text}"
        );
        assert!(!text.contains("failed connection"), "{text}");
    }
}
