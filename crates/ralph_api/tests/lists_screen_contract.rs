#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test code")]
#[allow(dead_code, reason = "each test crate uses a subset of the helpers")]
mod common;

use common::{Host, TestServer};

fn fetch(path: &str) -> String {
    let server = TestServer::start();
    let cookie = format!("{}={}", server.cookie_name(), server.token());
    let reply = server.exchange("GET", path, Host::Own, &[("Cookie", cookie.as_str())]);
    assert_eq!(reply.status, 200);
    reply.body
}

fn block(js: &str, start: &str) -> String {
    let from = js.find(start).unwrap();
    let rest = &js[from..];
    let end = rest[1..]
        .find("\nfunction ")
        .map_or(rest.len(), |at| at + 1);
    rest[..end].to_string()
}

#[test]
fn the_tables_have_the_agreed_columns() {
    let js = fetch("/app.js");
    for columns in [
        "[\"Worker\", \"Thread\", \"Harness\", \"State\", \"Pending\", \"Ticket\", \"Last report\"]",
        "[\"Task\", \"Thread\", \"Kind\", \"Status\", \"Runs at\", \"Repeat\", \"Late\"]",
        "[\"Watch\", \"Thread\", \"Kind\", \"Started\", \"Wakes\", \"Expires\"]",
    ] {
        assert!(js.contains(columns), "{columns}");
    }
}

#[test]
fn workers_use_the_server_tone_and_schedules_map_the_status() {
    let js = fetch("/app.js");
    assert!(js.contains("listPill(row.state, row.tone)"));
    assert!(js.contains("pending: \"info\""));
    assert!(js.contains("running: \"ok\""));
    assert!(js.contains("proposed: \"neutral\""));
    assert!(js.contains("row.late ? listPill(\"late\", \"bad\")"));
    assert!(js.contains("persistent: \"accent\""));
    assert!(js.contains("normal: \"neutral\""));
}

#[test]
fn a_failure_is_an_alert_with_the_name_the_why_and_a_retry_button() {
    let js = fetch("/app.js");
    let failed = block(&js, "function listFailure");
    assert!(failed.contains("role: \"alert\""));
    assert!(failed.contains(" did not load"));
    assert!(failed.contains("error.why"));
    assert!(failed.contains("class: \"btn\""));
    for name in ["Workers", "Schedules", "Watches"] {
        assert!(js.contains(&format!("name: \"{name}\"")), "{name}");
    }
}

#[test]
fn the_router_picks_the_list_screens_by_route() {
    let shown = block(&fetch("/app.js"), "async function show(");
    assert!(shown.contains("LISTS[state.route]"));
    assert!(shown.contains("drawList(main, list, data)"));
    assert!(shown.contains("listFailure(list.name, error"));
}
