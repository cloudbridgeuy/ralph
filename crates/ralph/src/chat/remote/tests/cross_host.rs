use super::super::{dial, greet, handle};
use super::{at, pair_session};
use ralph_core::chat_socket::StoreKey;
use ralph_core::serve_remote::RemotePath;
use ralph_server::chat::serve_proto::{
    decode_frame, encode_frame, ClientMsg, ServerMsg, SessionMeta, VERSION,
};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::time::{Duration, Instant};

fn refused_by_a_serve_speaking(older: u32) -> String {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("serve.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let serve = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        let _ = BufReader::new(&stream).read_line(&mut line);
        let reply = serde_json::json!({
            "v": older,
            "id": 0,
            "body": {
                "type": "error",
                "message": format!("Unsupported protocol version {VERSION}, expected {older}")
            }
        });
        let _ = writeln!(stream, "{reply}");
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let result = dial(&at(&socket), |stop| {
        greet(&at(&socket), || stop() || Instant::now() >= deadline)
    });
    serve.join().unwrap();
    let Err(error) = result else {
        panic!("expected version mismatch error, got Ok");
    };
    error.to_string()
}

#[test]
fn a_v22_client_on_a_v21_serve_is_refused_with_a_clear_message() {
    assert_eq!(
        refused_by_a_serve_speaking(21),
        "Protocol version mismatch: ralph serve speaks v21, this ralph chat speaks v22. Update or restart ralph so both hosts run the same version."
    );
}

#[test]
fn version_mismatch_names_both_versions_and_stops_dial() {
    let older = VERSION.saturating_sub(1);
    let message = refused_by_a_serve_speaking(older);
    assert!(
        message.contains(&format!("v{older}")) && message.contains(&format!("v{VERSION}")),
        "expected both versions named clearly, got: {message}"
    );
    assert!(
        message.contains("ralph serve") && message.contains("ralph chat"),
        "expected client/server roles named, got: {message}"
    );
    assert!(
        message.to_ascii_lowercase().contains("update")
            || message.to_ascii_lowercase().contains("restart"),
        "expected upgrade/restart guidance, got: {message}"
    );
}

#[test]
fn remote_mute_persists_on_serve_and_survives_idle_sync() {
    let server_store = tempfile::tempdir().unwrap();
    let (session, server) = pair_session(Duration::from_secs(2));
    let store_path = server_store.path().to_path_buf();
    let serve = std::thread::spawn(move || {
        let mut reader = BufReader::new(&server);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let frame = decode_frame::<ClientMsg>(line.trim_end()).unwrap();
        let ClientMsg::Mute { op } = frame.body else {
            panic!("expected Mute frame, got {:?}", frame.body);
        };
        let reply = crate::serve::remote_ops::mute(&store_path, op);
        let mut writer = &server;
        writer
            .write_all(encode_frame(frame.id, &reply).as_bytes())
            .unwrap();
        op
    });
    assert!(handle(&session, "/mute 30m").is_ok());
    let op = serve.join().unwrap();
    assert!(matches!(
        op,
        ralph_server::chat::serve_proto::MuteOp::Set { .. }
    ));
    assert!(ralph_core::chat_mute::mute_path(server_store.path()).exists());
    assert!(session.alert.marker().is_some());
    assert!(!session.alert.sync());
    assert!(session.alert.marker().is_some());
}

#[test]
fn remote_help_works_when_store_path_is_absent_on_client() {
    let (session, mut server) = pair_session(Duration::from_secs(2));
    let meta = SessionMeta {
        store: RemotePath::parse("/no-such-remote-host/store").unwrap(),
        store_key: StoreKey::of(Path::new("/no-such-remote-host/store")),
        config_path: RemotePath::parse("/no-such-remote-host/config.toml").unwrap(),
        skills: Vec::new(),
    };
    super::super::idle::lock(&session.stream).meta = Some(meta);
    server.shutdown(Shutdown::Write).unwrap();
    let flow = handle(&session, "/help");
    drop(session);
    let mut sent = String::new();
    server.read_to_string(&mut sent).unwrap();
    assert!(
        flow.is_ok(),
        "expected /help to succeed without hitting socket/disk, got: {flow:?}"
    );
    assert!(
        sent.is_empty(),
        "expected /help to send zero Store frames, sent: {sent:?}"
    );
}

#[test]
fn cross_host_recap_reads_server_log_and_repo_unpushed() {
    let data = ralph_core::chat_recap::RecapData {
        last_at: (chrono::Utc::now() - chrono::Duration::minutes(12)).to_rfc3339(),
        asked: Some("deploy fix".to_string()),
        next: Some("Check logs.".to_string()),
        workers: 1,
        unpushed: 2,
    };
    let (session, mut server) = pair_session(Duration::from_secs(2));
    server
        .write_all(
            encode_frame(
                1,
                &ralph_server::chat::serve_proto::ServerMsg::Recap { data: Some(data) },
            )
            .as_bytes(),
        )
        .unwrap();
    server.shutdown(Shutdown::Write).unwrap();
    let mut rendered = Vec::new();
    let result = super::super::editor::recap_to(&session, &mut rendered);
    drop(session);
    let mut sent = String::new();
    server.read_to_string(&mut sent).unwrap();
    let frames: Vec<ClientMsg> = sent
        .lines()
        .map(|line| decode_frame::<ClientMsg>(line).unwrap().body)
        .collect();
    assert!(result.is_ok(), "recap failed: {result:?}");
    assert_eq!(frames, vec![ClientMsg::Recap { thread: None }]);
    let text = String::from_utf8(rendered).unwrap();
    assert!(text.contains("deploy fix"), "{text:?}");
    assert!(text.contains("2 unpushed"), "{text:?}");
}

#[test]
fn cross_host_rerender_and_resize_reprint_without_local_store() {
    let reprint = ralph_core::chat_rerender::Reprint {
        header: "reply #1".to_string(),
        markdown: "Hello **world**".to_string(),
    };
    let (session, mut server) = pair_session(Duration::from_secs(2));
    server
        .write_all(
            encode_frame(
                1,
                &ralph_server::chat::serve_proto::ServerMsg::Reprint { reprint },
            )
            .as_bytes(),
        )
        .unwrap();
    server.shutdown(Shutdown::Write).unwrap();
    let flow = handle(&session, "/rerender 1");
    drop(session);
    let mut sent = String::new();
    server.read_to_string(&mut sent).unwrap();
    let frames: Vec<ClientMsg> = sent
        .lines()
        .map(|line| decode_frame::<ClientMsg>(line).unwrap().body)
        .collect();
    assert!(flow.is_ok(), "rerender failed: {flow:?}");
    assert_eq!(
        frames,
        vec![ClientMsg::Reprint {
            thread: None,
            nth: std::num::NonZeroUsize::MIN,
        }]
    );

    let state = crate::chat::resize::Resize::default();
    state.reprinted(80);
    let (sink, printer) = std::sync::mpsc::sync_channel(16);
    let idle = std::sync::atomic::AtomicBool::new(true);
    let resized = std::sync::atomic::AtomicBool::new(false);
    let done = std::sync::atomic::AtomicBool::new(false);
    super::super::local::paint_reply(false, false, |display| {
        crate::chat::resize::RemoteWatch {
            resized: &resized,
            done: &done,
            at_prompt: &idle,
            state: &state,
            display,
            sink,
            fetch: || Some("Remote reply.".to_string()),
        }
        .settle(48);
    });
    let printed = printer.try_recv().unwrap();
    assert!(printed.contains("48 cols"), "{printed:?}");
    assert!(printed.contains("Remote reply."), "{printed:?}");
}

#[test]
fn cross_host_ctrl_g_edits_local_temp_file_with_server_prefill() {
    use std::os::unix::fs::PermissionsExt;

    let mut line = reedline::Reedline::create();
    let script = vec![
        "/bin/sh".to_string(),
        "-c".to_string(),
        "printf 'Edited remote draft\\n' >> \"$1\"".to_string(),
        "sh".to_string(),
    ];
    crate::chat::editor::edit_draft_with_reply(&mut line, "Last server reply", &script).unwrap();
    assert_eq!(line.current_buffer_contents(), "Edited remote draft");

    let mode_check = vec![
        "/bin/sh".to_string(),
        "-c".to_string(),
        "stat -f '%Lp' \"$1\" 2>/dev/null || stat -c '%a' \"$1\"".to_string(),
        "sh".to_string(),
    ];
    let edited = crate::chat::editor::edit_temp_file(&mode_check, ".md", "seed").unwrap();
    assert_eq!(edited, "seed");
    let mut temp = tempfile::Builder::new().suffix(".md").tempfile().unwrap();
    std::io::Write::write_all(&mut temp, b"seed").unwrap();
    let mode = temp.as_file().metadata().unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    let mut queued = reedline::Reedline::create();
    crate::chat::editor::edit_queue_draft_temp(&mut queued, &script).unwrap();
    assert_eq!(queued.current_buffer_contents(), "Edited remote draft");
}

#[test]
fn cross_host_history_persists_across_reconnect_and_enables_ctrl_q() {
    use ralph_server::chat::serve_proto::{HistoryOp, ServerMsg};
    use reedline::EditCommand;
    use std::io::BufRead;
    use std::os::unix::net::UnixListener;

    let server_store = tempfile::tempdir().unwrap();
    let saved = crate::serve::remote_ops::history_for(
        server_store.path(),
        HistoryOp::Append {
            lines: vec!["first\nline".to_string(), "second".to_string()],
        },
    );
    assert!(matches!(saved, ServerMsg::History { .. }));
    let loaded = crate::serve::remote_ops::history_for(server_store.path(), HistoryOp::Load);
    let ServerMsg::History { lines } = loaded else {
        panic!("expected History reply");
    };
    assert_eq!(lines, vec!["first\nline".to_string(), "second".to_string()]);

    let sock_dir = tempfile::tempdir().unwrap();
    let socket = sock_dir.path().join("serve.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let side_store = server_store.path().to_path_buf();
    let side_server = std::thread::spawn(move || {
        let (mut conn, _) = listener.accept().unwrap();
        let mut reader = std::io::BufReader::new(conn.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        conn.write_all(
            encode_frame(1, &ralph_server::chat::serve_proto::hello_reply(VERSION)).as_bytes(),
        )
        .unwrap();
        line.clear();
        reader.read_line(&mut line).unwrap();
        let frame = decode_frame::<ClientMsg>(line.trim_end()).unwrap();
        let reply = match frame.body {
            ClientMsg::History { op, .. } => crate::serve::remote_ops::history_for(&side_store, op),
            other => panic!("unexpected side frame: {other:?}"),
        };
        conn.write_all(encode_frame(frame.id, &reply).as_bytes())
            .unwrap();
    });

    let (mut session, mut server) = pair_session(Duration::from_secs(2));
    session.target = at(&socket);
    server
        .write_all(
            encode_frame(
                1,
                &ServerMsg::History {
                    lines: vec!["prior prompt".to_string()],
                },
            )
            .as_bytes(),
        )
        .unwrap();
    server.shutdown(Shutdown::Write).unwrap();
    let setup = super::super::editor::PromptSetup {
        prefixes: false,
        recap: false,
        wrap_cap: None,
        thinking: ralph_core::chat_thinking::ThinkingMode::Off,
        pair: None,
    };
    let break_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut prompt = super::super::editor::PromptEditor::new(&session, &setup, &break_flag);
    assert!(prompt.saves_history());
    prompt
        .buffer_mut()
        .run_edit_commands(&[EditCommand::InsertString("stashed draft".to_string())]);
    prompt.trigger_key(crate::chat::editor::STASH_DRAFT);
    assert_eq!(prompt.buffer_mut().current_buffer_contents(), "");
    prompt.save_unsent();
    drop(prompt);
    side_server.join().unwrap();
    drop(session);

    let mut sent = String::new();
    server.read_to_string(&mut sent).unwrap();
    let frames: Vec<ClientMsg> = sent
        .lines()
        .map(|line| decode_frame::<ClientMsg>(line).unwrap().body)
        .collect();
    assert_eq!(
        frames,
        vec![ClientMsg::History {
            thread: None,
            op: HistoryOp::Load,
        }]
    );
    let after = crate::serve::remote_ops::history_for(server_store.path(), HistoryOp::Load);
    let ServerMsg::History { lines } = after else {
        panic!("expected History reply");
    };
    assert!(
        lines.iter().any(|line| line == "stashed draft"),
        "{lines:?}"
    );
}

#[test]
fn cross_host_tab_completion_lists_server_workers_and_threads() {
    use ralph_core::chat_status::{Status, WorkerState};
    use ralph_core::chat_thread::{RowState, ThreadId, ThreadLabel};
    use ralph_core::chat_thread_id::ThreadRow;
    use ralph_core::program_status::Phase;
    use ralph_server::chat::serve_proto::{status_frame, ServerMsg};
    use reedline::Completer;
    use std::io::BufRead;
    use std::os::unix::net::UnixListener;

    let sock_dir = tempfile::tempdir().unwrap();
    let socket = sock_dir.path().join("serve.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = std::thread::spawn(move || {
        let (mut conn, _) = listener.accept().unwrap();
        let mut reader = std::io::BufReader::new(conn.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        conn.write_all(
            encode_frame(1, &ralph_server::chat::serve_proto::hello_reply(VERSION)).as_bytes(),
        )
        .unwrap();
        line.clear();
        reader.read_line(&mut line).unwrap();
        let frame = decode_frame::<ClientMsg>(line.trim_end()).unwrap();
        assert_eq!(frame.body, ClientMsg::Threads);
        let rows = vec![ThreadRow {
            id: ThreadId::parse("t1").unwrap(),
            label: ThreadLabel::parse("side").unwrap(),
            state: RowState::Open,
        }];
        conn.write_all(encode_frame(frame.id, &ServerMsg::Threads { rows }).as_bytes())
            .unwrap();
    });

    let (session, _pair) = pair_session(Duration::from_secs(2));
    let status = Status {
        workers: vec![WorkerState {
            id: "w1".to_string(),
            state: ralph_core::workers_view::RowState::Live(
                ralph_core::chat_status::WorkerActivity::Running,
            ),
        }],
        ..Status::default()
    };
    let bar = status_frame(&status, 0, Phase::Prompt);
    super::super::idle::lock(&session.stream)
        .live
        .takes(1, &bar);

    let mut completer = super::super::editor::remote_completer(
        std::sync::Arc::clone(&session.stream),
        at(&socket),
        None,
    );
    let worker_hits: Vec<String> = completer
        .complete("@w", 2)
        .suggestions()
        .iter()
        .map(|s| s.value.clone())
        .collect();
    assert!(
        worker_hits.iter().any(|v| v == "w1"),
        "expected w1 from Bar status, got: {worker_hits:?}"
    );
    let thread_hits: Vec<String> = completer
        .complete("/thread switch si", 17)
        .suggestions()
        .iter()
        .map(|s| s.value.clone())
        .collect();
    server.join().unwrap();
    assert!(
        thread_hits.iter().any(|v| v == "side"),
        "expected remote thread completion without local store, got: {thread_hits:?}"
    );
}

#[test]
fn cross_host_diff_runs_on_server_repo_and_snapshots() {
    use ralph_core::diff_command::DiffTarget;
    use ralph_core::serve_remote::BlobChunk;
    use ralph_server::chat::serve_proto::ServerMsg;

    // 1. Server-side git diff in open.cwd + --output/--ext-diff guard.
    let repo = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {:?}", out.stderr);
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test"]);
    std::fs::write(repo.path().join("a.txt"), "one\n").unwrap();
    git(&["add", "a.txt"]);
    git(&["commit", "-q", "-m", "init"]);
    std::fs::write(repo.path().join("a.txt"), "one\ntwo\n").unwrap();

    let mut chunks = Vec::new();
    let reply = crate::serve::diff::diff_in(
        store.path(),
        repo.path(),
        DiffTarget::Now(Vec::new()),
        |chunk| {
            chunks.push(chunk);
            Ok(())
        },
    )
    .unwrap();
    assert!(matches!(reply, ServerMsg::DiffDone { empty: false, .. }));
    let diff_text = ralph_core::serve_remote::reassemble_utf8(&chunks).unwrap();
    assert!(diff_text.contains("+two"), "{diff_text:?}");

    for forbidden in ["--output=/tmp/x", "--output", "--ext-diff"] {
        let refused = crate::serve::diff::diff_in(
            store.path(),
            repo.path(),
            DiffTarget::Now(vec![forbidden.to_string()]),
            |_| Ok(()),
        )
        .unwrap();
        assert!(
            matches!(refused, ServerMsg::Error { .. }),
            "expected refusal for {forbidden}"
        );
    }

    // 2. Client /diff sends ClientMsg::Diff and streams BlobChunk + DiffDone.
    let (session, mut server) = pair_session(Duration::from_secs(2));
    server
        .write_all(
            encode_frame(
                1,
                &ServerMsg::BlobChunk(BlobChunk::Utf8("diff --git a/a.txt b/a.txt\n+two\n".into())),
            )
            .as_bytes(),
        )
        .unwrap();
    server
        .write_all(
            encode_frame(
                1,
                &ServerMsg::DiffDone {
                    note: None,
                    empty: false,
                },
            )
            .as_bytes(),
        )
        .unwrap();
    server.shutdown(Shutdown::Write).unwrap();
    let flow = handle(&session, "/diff now");
    drop(session);
    let mut sent = String::new();
    server.read_to_string(&mut sent).unwrap();
    let frames: Vec<ClientMsg> = sent
        .lines()
        .map(|line| decode_frame::<ClientMsg>(line).unwrap().body)
        .collect();
    assert!(flow.is_ok(), "diff failed: {flow:?}");
    assert_eq!(
        frames,
        vec![ClientMsg::Diff {
            thread: None,
            target: DiffTarget::Now(Vec::new()),
        }]
    );
}

#[test]
fn cross_host_view_fetches_server_markdown_over_socket() {
    use ralph_core::chat_view::ViewPath;
    use ralph_core::serve_remote::{BlobChunk, RemotePath};
    use ralph_server::chat::serve_proto::ServerMsg;

    let server_cwd = tempfile::tempdir().unwrap();
    std::fs::write(server_cwd.path().join("README.md"), "# Remote doc\n").unwrap();
    let mut chunks = Vec::new();
    let done = crate::serve::files::view_in(
        server_cwd.path(),
        &ViewPath::parse("README.md").unwrap(),
        |chunk| {
            chunks.push(chunk);
            Ok(())
        },
    )
    .unwrap();
    assert!(matches!(done, ServerMsg::ViewDone { .. }));
    let text = ralph_core::serve_remote::reassemble_utf8(&chunks).unwrap();
    assert_eq!(text, "# Remote doc\n");

    let (session, mut server) = pair_session(Duration::from_secs(2));
    server
        .write_all(
            encode_frame(
                1,
                &ServerMsg::BlobChunk(BlobChunk::Utf8("# Remote\n".into())),
            )
            .as_bytes(),
        )
        .unwrap();
    server
        .write_all(
            encode_frame(
                1,
                &ServerMsg::ViewDone {
                    shown: RemotePath::parse("/remote/README.md").unwrap(),
                    base_dir: RemotePath::parse("/remote").unwrap(),
                },
            )
            .as_bytes(),
        )
        .unwrap();
    server.shutdown(Shutdown::Write).unwrap();
    let flow = handle(&session, "/view --inline README.md");
    drop(session);
    let mut sent = String::new();
    server.read_to_string(&mut sent).unwrap();
    let frames: Vec<ClientMsg> = sent
        .lines()
        .map(|line| decode_frame::<ClientMsg>(line).unwrap().body)
        .collect();
    assert!(flow.is_ok(), "view failed: {flow:?}");
    assert_eq!(
        frames,
        vec![ClientMsg::View {
            thread: None,
            path: ViewPath::parse("README.md").unwrap(),
        }]
    );
}

#[test]
fn cross_host_send_it_edit_round_trips_plan_content() {
    use ralph_server::chat::serve_proto::{AskKind, AskReply, EditOutcome, ServerMsg};

    let (mut session, mut server) = pair_session(Duration::from_secs(2));
    session.editor = vec![
        "/bin/sh".to_string(),
        "-c".to_string(),
        "sleep 0.3 && test -f \"$1\" && printf 'edited = true\\n' >> \"$1\"".to_string(),
        "sh".to_string(),
    ];
    server
        .write_all(
            encode_frame(
                1,
                &ServerMsg::Ask {
                    ask: AskKind::Edit {
                        name: "run.toml".to_string(),
                        content: "name = \"plan\"\n".to_string(),
                    },
                },
            )
            .as_bytes(),
        )
        .unwrap();
    let serve = std::thread::spawn(move || {
        let mut frames = Vec::new();
        for line in BufReader::new(server.try_clone().unwrap()).lines() {
            let msg = decode_frame::<ClientMsg>(&line.unwrap()).unwrap().body;
            let replied = matches!(msg, ClientMsg::Reply { .. });
            frames.push(msg);
            if replied {
                break;
            }
        }
        let _ = server.write_all(encode_frame(1, &ServerMsg::TurnDone).as_bytes());
        frames
    });
    let cancel = ralph_core::cancel::CancelToken::default();
    let _ = session.exchange_frames(1, &ClientMsg::Status { thread: None }, &cancel);
    drop(session);
    let frames = serve.join().unwrap();
    assert!(
        frames.iter().any(|msg| matches!(
            msg,
            ClientMsg::Reply {
                answer: AskReply::Edited(EditOutcome::Saved { content })
            } if content == "name = \"plan\"\nedited = true\n"
        )),
        "expected /send-it edit to round-trip edited content; sent: {frames:?}"
    );
}

#[test]
fn an_edit_question_and_its_reply_survive_the_wire() {
    use ralph_server::chat::serve_proto::{AskKind, AskReply, EditOutcome, ServerMsg};

    let ask = ServerMsg::Ask {
        ask: AskKind::Edit {
            name: "run.toml".into(),
            content: "name = \"plan\"\n".into(),
        },
    };
    assert_eq!(
        super::super::on_frame(ask),
        super::super::Step::Edit {
            name: "run.toml".into(),
            content: "name = \"plan\"\n".into(),
        }
    );
    for edited in [
        EditOutcome::Saved {
            content: "updated".into(),
        },
        EditOutcome::Unchanged,
        EditOutcome::Failed {
            reason: "editor exited".into(),
        },
    ] {
        let line = encode_frame(
            3,
            &ClientMsg::Reply {
                answer: AskReply::Edited(edited.clone()),
            },
        );
        let decoded = decode_frame::<ClientMsg>(line.trim_end()).unwrap();
        assert_eq!(
            decoded.body,
            ClientMsg::Reply {
                answer: AskReply::Edited(edited)
            }
        );
    }
}

#[test]
fn cross_host_ctrl_v_uploads_image_to_server_attachments() {
    use ralph_server::chat::serve_proto::AttachmentMsg;
    use std::io::BufRead;
    use std::os::unix::net::UnixListener;

    let png: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, b'I', b'D', b'A', b'T', 0x78, 0x9c, 0x63, 0x60,
        0x60, 0x60, 0xf8, 0x0f, 0x00, 0x01, 0x04, 0x01, 0x00, 0x18, 0xdd, 0x8d, 0xb4, 0x00, 0x00,
        0x00, 0x00, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82,
    ];
    let server_store = tempfile::tempdir().unwrap();
    let sock_dir = tempfile::tempdir().unwrap();
    let socket = sock_dir.path().join("serve.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let store_path = server_store.path().to_path_buf();
    let server = std::thread::spawn(move || {
        let (mut conn, _) = listener.accept().unwrap();
        let mut reader = std::io::BufReader::new(conn.try_clone().unwrap());
        let mut upload = None;
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap() > 0 {
            let frame = decode_frame::<ClientMsg>(line.trim_end()).unwrap();
            let reply = match frame.body {
                ClientMsg::Hello { .. } => ralph_server::chat::serve_proto::hello_reply(VERSION),
                ClientMsg::Attachment(AttachmentMsg::Begin { bytes, sha256, .. }) => {
                    crate::serve::files::begin_upload(&store_path, bytes, sha256, &mut upload)
                }
                ClientMsg::Attachment(other) => {
                    crate::serve::files::step_upload(&mut upload, other)
                }
                other => panic!("unexpected frame: {other:?}"),
            };
            conn.write_all(encode_frame(frame.id, &reply).as_bytes())
                .unwrap();
            line.clear();
        }
    });

    let remote_path = super::super::editor::upload_image_bytes(&at(&socket), None, &png).unwrap();
    server.join().unwrap();
    let saved = Path::new(remote_path.as_str());
    assert!(saved.starts_with(server_store.path().join("attachments")));
    assert_eq!(std::fs::read(saved).unwrap(), png);
}

#[test]
fn cross_host_reply_renders_server_image_inline() {
    use ralph_server::chat::serve_proto::ServerMsg;
    use std::io::BufRead;
    use std::os::unix::net::UnixListener;

    let png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00\x90wS\xde";
    let server_cwd = tempfile::tempdir().unwrap();
    std::fs::write(server_cwd.path().join("pic.png"), png).unwrap();
    let sock_dir = tempfile::tempdir().unwrap();
    let socket = sock_dir.path().join("serve.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let cwd = server_cwd.path().to_path_buf();
    let server = std::thread::spawn(move || {
        let (mut conn, _) = listener.accept().unwrap();
        let mut reader = std::io::BufReader::new(conn.try_clone().unwrap());
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap() > 0 {
            let frame = decode_frame::<ClientMsg>(line.trim_end()).unwrap();
            match frame.body {
                ClientMsg::Hello { .. } => {
                    conn.write_all(
                        encode_frame(
                            frame.id,
                            &ralph_server::chat::serve_proto::hello_reply(VERSION),
                        )
                        .as_bytes(),
                    )
                    .unwrap();
                }
                ClientMsg::ReadImage { path, .. } => {
                    let done = crate::serve::files::read_image_in(&cwd, &path, |chunk| {
                        conn.write_all(
                            encode_frame(frame.id, &ServerMsg::BlobChunk(chunk)).as_bytes(),
                        )
                    })
                    .unwrap();
                    conn.write_all(encode_frame(frame.id, &done).as_bytes())
                        .unwrap();
                }
                other => panic!("unexpected frame: {other:?}"),
            }
            line.clear();
        }
    });

    let image = super::super::display::fetch_remote_image(&at(&socket), "pic.png");
    server.join().unwrap();
    assert_eq!(image.bytes.as_deref(), Some(png.as_slice()));
}

#[test]
fn dead_tunnel_unanswered_bar_triggers_redial() {
    use super::super::idle::{Ended, IdleStep, Wire};
    use super::super::redial::tick;
    use std::os::unix::net::UnixStream;
    use std::time::Instant;

    let (client, _silent_server) = UnixStream::pair().unwrap();
    let mut wire = Wire::new(client);
    let start = Instant::now();
    wire.live.watch(None, start);
    let _frame = wire.live.request(start).unwrap();
    let steps = tick(
        &mut wire,
        &at(Path::new("/no-such-socket")),
        start + Duration::from_secs(6),
    );
    assert!(
        steps
            .iter()
            .any(|step| matches!(step, IdleStep::End(Ended::ServeClosed))),
        "expected unanswered Bar after 5s to end wire and trigger Redial, got {} steps",
        steps.len()
    );
}

#[test]
fn cross_host_web_prints_clear_same_host_message() {
    use ralph_core::chat_status::WebCommand;
    use ralph_server::chat::serve_proto::ServerMsg;

    let (session, mut server) = pair_session(Duration::from_secs(2));
    server
        .write_all(
            encode_frame(
                1,
                &ServerMsg::Store {
                    path: "/no-such-remote-host/store".into(),
                },
            )
            .as_bytes(),
        )
        .unwrap();
    server.shutdown(Shutdown::Write).unwrap();
    let mut out = Vec::new();
    let result = super::super::local::web_to(
        &session,
        WebCommand::Show(Default::default()),
        true,
        &mut out,
    );
    let text = String::from_utf8(out).unwrap();
    assert!(
        result.is_ok() && text.contains("host running ralph serve"),
        "expected clear same-host /web refusal, got result={result:?}, out={text:?}"
    );
}

#[test]
fn a_connected_client_sends_a_skill_close_to_a_command() {
    let (session, mut server) = pair_session(Duration::from_secs(5));
    super::super::idle::lock(&session.stream).meta = Some(SessionMeta {
        store: RemotePath::parse("/hostA/store").unwrap(),
        store_key: StoreKey::of(Path::new("/hostA/store")),
        config_path: RemotePath::parse("/hostA/config.toml").unwrap(),
        skills: vec!["threads".to_string()],
    });
    let done = encode_frame(1, &ServerMsg::TurnDone);
    server.write_all(done.as_bytes()).unwrap();
    server.shutdown(Shutdown::Write).unwrap();
    assert!(handle(&session, "/threads ls").is_ok());
    assert_eq!(session.prefill.take(), None);
    drop(session);
    let mut frames = String::new();
    server.read_to_string(&mut frames).unwrap();
    let sent = decode_frame::<ClientMsg>(frames.lines().next().unwrap()).unwrap();
    assert!(matches!(sent.body, ClientMsg::Send { text, .. } if text == "/threads ls"));
}

#[test]
fn connected_tour_completes_server_workers() {
    use ralph_core::chat_status::{Status, WorkerActivity, WorkerState};
    use ralph_core::program_status::Phase;
    use ralph_core::workers_view::RowState;
    use ralph_server::chat::serve_proto::status_frame;
    use reedline::Completer;

    let (session, _pair) = pair_session(Duration::from_secs(2));
    let status = Status {
        workers: vec![WorkerState {
            id: "w1".to_string(),
            state: RowState::Live(WorkerActivity::Running),
        }],
        ..Status::default()
    };
    super::super::idle::lock(&session.stream)
        .live
        .takes(1, &status_frame(&status, 0, Phase::Prompt));
    let mut completer = super::super::editor::remote_completer(
        std::sync::Arc::clone(&session.stream),
        at(Path::new("/nonexistent/serve.sock")),
        None,
    );
    let hits: Vec<String> = completer
        .complete("/tour worker w", 14)
        .suggestions()
        .iter()
        .map(|hit| hit.value.clone())
        .collect();
    assert_eq!(hits, ["w1"]);
}
