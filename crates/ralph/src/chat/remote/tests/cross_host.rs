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
