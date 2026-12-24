#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test code")]
#[allow(dead_code, reason = "each test crate uses a subset of the helpers")]
mod common;

use common::TestServer;

const OVER_CAP: usize = 256 * 1024 + 1;

#[test]
fn over_cap_length_without_token_is_413() {
    let server = TestServer::start();
    let head = format!(
        "POST /api/health HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {OVER_CAP}\r\nConnection: close\r\n\r\nabc",
        server.own_host()
    );
    let reply = server.send_raw(head.as_bytes());
    assert_eq!(reply.status, 413);
    assert_eq!(reply.body, r#"{"error":"too large"}"#);
}
