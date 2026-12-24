#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test code")]
#[allow(dead_code, reason = "each test crate uses a subset of the helpers")]
mod common;

use common::{assert_golden, Host, TestServer};

#[test]
fn tokens_with_token() {
    let server = TestServer::start();
    let target = format!("/tokens.css?token={}", server.token());
    let reply = server.exchange("GET", &target, Host::Own, &[]);
    assert_golden("tokens_with_token", &reply);
}
