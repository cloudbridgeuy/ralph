use super::super::{dial, greet};
use ralph_server::chat::serve_proto::VERSION;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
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
