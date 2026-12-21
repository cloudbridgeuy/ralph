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
                "! main config chat: MCP server \"mcptools\" not found in ~/.claude.json; continuing without it\n"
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
        .split_once(" ! main config ")
        .expect("scoped Config row");
    chrono::NaiveTime::parse_from_str(at, "%H:%M:%S").expect("local timestamp");
    assert_eq!(detail, expected);
    assert!(!text
        .lines()
        .any(|line| line.starts_with("Warning:") || line == expected));
}
