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
fn a_v20_client_is_refused_by_a_v21_serve_and_the_connection_closes() {
    let fixture = Fixture::start();
    let stream = UnixStream::connect(&fixture.socket).expect("connect");
    stream.set_read_timeout(Some(DEADLINE)).expect("timeout");
    let hello = json!({"v": 20, "id": 1, "body": {"type": "hello", "proto": 20}});
    writeln!(&stream, "{hello}").expect("write hello");
    let mut replies = BufReader::new(&stream);
    let mut line = String::new();
    replies.read_line(&mut line).expect("refusal");
    let refusal: Value = serde_json::from_str(&line).expect("frame");
    assert_eq!(refusal["body"]["type"], "error", "{refusal}");
    assert_eq!(
        refusal["body"]["message"],
        format!("Protocol version mismatch: client speaks v20, ralph serve speaks v{VERSION}. Update or restart ralph so both hosts run the same version.")
    );
    line.clear();
    assert_eq!(replies.read_line(&mut line).expect("close"), 0, "{line}");
}
