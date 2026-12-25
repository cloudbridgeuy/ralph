#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test code")]
#[allow(dead_code, reason = "each test crate uses a subset of the helpers")]
mod common;

use common::TestServer;

#[test]
fn unauthorised_render_is_401_without_the_body() {
    let server = TestServer::start();
    let head = format!(
        "POST /api/render HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nExpect: 100-continue\r\nContent-Length: 262144\r\nConnection: close\r\n\r\n",
        server.own_host()
    );
    assert_eq!(server.send_raw(head.as_bytes()).status, 401);
}
