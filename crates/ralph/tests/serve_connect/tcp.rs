use super::{Fixture, DEADLINE};
use ralph_server::chat::serve_proto::VERSION;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};

fn tcp_addr(serve_err: &str) -> Option<SocketAddr> {
    serve_err
        .lines()
        .find_map(|line| line.split("also on ralph://").nth(1))
        .and_then(|rest| rest.split_once("/?token=…"))
        .and_then(|(authority, _)| authority.parse().ok())
}

fn serve_on_loopback() -> (Fixture, SocketAddr) {
    let dir = tempfile::tempdir().expect("temp dir");
    Fixture::prepare(dir.path(), "");
    let fixture = Fixture::start_prepared(dir, &["--listen", "127.0.0.1:0"]);
    let addr = fixture.wait_for("serve to listen on tcp", |f| tcp_addr(&f.read("serve.err")));
    (fixture, addr)
}

#[test]
fn tcp_client_without_token_gets_refused_and_exits() {
    let (_fixture, addr) = serve_on_loopback();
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
