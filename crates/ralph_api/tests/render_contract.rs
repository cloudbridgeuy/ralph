#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test code")]
#[allow(dead_code, reason = "each test crate uses a subset of the helpers")]
mod common;

use common::{assert_golden, Reply, TestServer};

fn authed(server: &TestServer, headers: &str, body: &[u8]) -> Reply {
    let head = format!(
        "POST /api/render?token={} HTTP/1.1\r\nHost: {}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
        server.token(),
        server.own_host(),
        body.len()
    );
    server.send_raw(&[head.as_bytes(), body].concat())
}

const JSON: &str = "Content-Type: application/json\r\n";

#[test]
fn render_ok() {
    let server = TestServer::start();
    let reply = authed(&server, JSON, br##"{"markdown":"# Hi\n\n**bold** text"}"##);
    assert_golden("render_ok", &reply);
}

#[test]
fn render_ok_hostile() {
    let server = TestServer::start();
    let reply = authed(
        &server,
        JSON,
        br#"{"markdown":"<script>alert(1)</script> [a](javascript:x)"}"#,
    );
    assert_golden("render_ok_hostile", &reply);
}

#[test]
fn render_405() {
    let server = TestServer::start();
    let reply = server.exchange(
        "GET",
        &format!("/api/render?token={}", server.token()),
        common::Host::Own,
        &[],
    );
    assert_golden("render_405", &reply);
}

#[test]
fn render_400() {
    let server = TestServer::start();
    assert_golden("render_400", &authed(&server, JSON, b"not json"));
    for body in [&b"{\"markdown\":\"\xff\"}"[..], b""] {
        assert_eq!(authed(&server, JSON, body).status, 400, "{body:?}");
    }
}

#[test]
fn render_415() {
    let server = TestServer::start();
    let reply = authed(
        &server,
        "Content-Type: text/plain\r\n",
        br#"{"markdown":"x"}"#,
    );
    assert_golden("render_415", &reply);
    assert_eq!(authed(&server, "", br#"{"markdown":"x"}"#).status, 415);
}

#[test]
fn render_api_spec_ok_and_escapes_script_golden() {
    let server = TestServer::start();
    let ok_spec = concat!(
        r#"{"op":"add","path":"/root","value":"c"}\n"#,
        r#"{"op":"add","path":"/state","value":{"n":"3"}}\n"#,
        r#"{"op":"add","path":"/elements/c","value":{"type":"Card","props":{"title":"Status","subtitle":"live","tone":"ok"},"children":["p","b","x"]}}\n"#,
        r#"{"op":"add","path":"/elements/p","value":{"type":"Pill","props":{"label":"green","tone":"ok"},"children":[]}}\n"#,
        r#"{"op":"add","path":"/elements/b","value":{"type":"ProgressBar","props":{"label":"Done","value":3,"max":4,"detail":"75%","tone":"accent"},"children":[]}}\n"#,
        r#"{"op":"add","path":"/elements/x","value":{"type":"Callout","props":{"title":"<script>x</script>","body":"safe & <b>text</b>","tone":"warn"},"children":[]}}"#,
    );
    let body = format!(r#"{{"spec":"{}"}}"#, ok_spec.replace('"', "\\\""));
    let reply = authed(&server, JSON, body.as_bytes());
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert!(!reply.body.contains("<script>"), "{}", reply.body);
    assert_golden("render_spec_ok", &reply);

    let bad = br#"{"spec":"{\"root\":\"a\",\"elements\":{\"a\":{\"type\":\"Unknown\",\"props\":{},\"children\":[]}}}"}"#;
    let bad_reply = authed(&server, JSON, bad);
    assert_eq!(bad_reply.status, 400);
    assert_golden("render_spec_400", &bad_reply);
}
