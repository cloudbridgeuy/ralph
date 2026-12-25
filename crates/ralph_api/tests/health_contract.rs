#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test code")]
#[allow(dead_code, reason = "each test crate uses a subset of the helpers")]
mod common;

use common::{assert_golden, Host, TestServer};

fn health_with(
    name: &str,
    method: &str,
    target: impl Fn(&str) -> String,
    host: Host,
    headers: impl Fn(&str) -> Vec<(String, String)>,
) {
    let server = TestServer::start();
    let token = server.token().to_string();
    let cookie = server.cookie_name();
    let owned: Vec<(String, String)> = headers(&token)
        .into_iter()
        .map(|(name, value)| (name, value.replace("@cookie@", &cookie)))
        .collect();
    let borrowed: Vec<(&str, &str)> = owned
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let reply = server.exchange(method, &target(&token), host, &borrowed);
    assert_golden(name, &reply);
}

fn none(_: &str) -> Vec<(String, String)> {
    vec![]
}

fn header(name: &str, value: String) -> Vec<(String, String)> {
    vec![(name.to_string(), value)]
}

#[test]
fn bearer_token() {
    health_with(
        "bearer_token",
        "GET",
        |_| "/api/health".into(),
        Host::Own,
        |t| header("Authorization", format!("Bearer {t}")),
    );
}

#[test]
fn cookie_in_second_header() {
    health_with(
        "cookie_second_header_right",
        "GET",
        |_| "/api/health".into(),
        Host::Own,
        |t| {
            vec![
                ("Cookie".to_string(), "@cookie@=wrong".to_string()),
                ("Cookie".to_string(), format!("@cookie@={t}")),
            ]
        },
    );
}

#[test]
fn query_token() {
    health_with(
        "query_token",
        "GET",
        |t| format!("/api/health?token={t}"),
        Host::Own,
        none,
    );
}

#[test]
fn bad_host() {
    health_with(
        "bad_host",
        "GET",
        |t| format!("/api/health?token={t}"),
        Host::Named("evil.example"),
        none,
    );
}
