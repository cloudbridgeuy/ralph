use super::super::{dial, greet, handle};
use super::pair_session;
use ralph_core::chat_socket::StoreKey;
use ralph_core::serve_remote::RemotePath;
use ralph_server::chat::serve_proto::{
    decode_frame, encode_frame, ClientMsg, SessionMeta, VERSION,
};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::time::{Duration, Instant};

#[test]
fn version_mismatch_names_both_versions_and_stops_dial() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("serve.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let older = VERSION.saturating_sub(1);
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
    let result = dial(&socket, |stop| {
        greet(&socket, || stop() || Instant::now() >= deadline)
    });
    serve.join().unwrap();
    let Err(error) = result else {
        panic!("expected version mismatch error, got Ok");
    };
    let message = error.to_string();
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
            encode_frame(
                1,
                &ServerMsg::Hello {
                    proto: VERSION,
                    meta: None,
                },
            )
            .as_bytes(),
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
    session.socket = socket;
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
            encode_frame(
                1,
                &ServerMsg::Hello {
                    proto: VERSION,
                    meta: None,
                },
            )
            .as_bytes(),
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
        socket,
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
