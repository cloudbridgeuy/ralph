use super::{command, Fixture, Reaped, DEADLINE, REPLY};
use ralph_server::chat::serve_proto::VERSION;
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};

fn tcp_addr(serve_err: &str) -> Option<SocketAddr> {
    serve_err
        .lines()
        .find_map(|line| line.split("also on ralph://").nth(1))
        .and_then(|rest| rest.split_once("/?token=…"))
        .and_then(|(authority, _)| authority.parse().ok())
}

fn serve_on_loopback(listen: &str) -> (Fixture, SocketAddr) {
    let dir = tempfile::tempdir().expect("temp dir");
    Fixture::prepare(dir.path(), "");
    let fixture = Fixture::start_prepared(dir, &["--listen", listen]);
    let addr = fixture.wait_for("serve to listen on tcp", |f| tcp_addr(&f.read("serve.err")));
    (fixture, addr)
}

#[test]
fn tcp_client_without_token_gets_refused_and_exits() {
    let (_fixture, addr) = serve_on_loopback("127.0.0.1:0");
    let stream = TcpStream::connect(addr).expect("connect");
    stream.set_read_timeout(Some(DEADLINE)).expect("timeout");
    let hello = json!({"v": VERSION, "id": 1, "body": {"type": "hello", "proto": VERSION}});
    writeln!(&stream, "{hello}").expect("write hello");
    let mut replies = BufReader::new(stream);
    let mut line = String::new();
    replies.read_line(&mut line).expect("read refusal");
    let reply: Value = serde_json::from_str(&line).expect("frame");
    let refusal = json!({"type": "error", "message": "ralph serve: token refused"});
    assert_eq!(reply["body"], refusal);
    line.clear();
    assert_eq!(replies.read_line(&mut line).expect("read close"), 0);
}

#[test]
fn tcp_client_with_token_runs_a_turn_and_redials() {
    let port = TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("free port")
        .port();
    let listen = format!("127.0.0.1:{port}");
    let (mut fixture, addr) = serve_on_loopback(&listen);
    let token = fs::read_to_string(fixture.socket_dir().with_extension("token")).expect("token");
    fixture.connect = Some(format!("ralph://{addr}/?token={token}"));
    let (_client, pty) = fixture.attach();
    fixture.enter(&pty, "first turn", REPLY);
    fixture.serve.0.kill().expect("kill serve");
    fixture.serve.0.wait().expect("reap serve");
    let store = fixture.store().to_string_lossy().into_owned();
    let mut serve = command(
        fixture.root(),
        &["serve", "--store", &store, "--listen", &listen],
    );
    serve.stderr(File::create(fixture.root().join("serve.err")).expect("serve.err"));
    fixture.serve = Reaped(serve.spawn().expect("respawn serve"));
    fixture.enter(&pty, "second turn", REPLY);
    assert_eq!(fixture.read("turns.log").lines().count(), 2);
    assert!(!fixture.screen(&pty.output).contains(&token));
}
