#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test code")]
#[allow(dead_code, reason = "each test crate uses a subset of the helpers")]
mod common;

use common::{Host, TestServer};
use serde_json::Value;
use std::fs;

const FIXTURE: &str = include_str!("../../ralph_server/fixtures/config.toml");

#[test]
fn config_200_shape_and_redaction() {
    let server =
        TestServer::start_with_store(|dir| fs::write(dir.join("config.toml"), FIXTURE).unwrap());
    let target = format!("/api/config?token={}", server.token());
    let reply = server.exchange("GET", &target, Host::Own, &[]);
    assert_eq!(reply.status, 200, "{}", reply.body);
    let value = serde_json::from_slice::<Value>(&reply.body_bytes).unwrap();
    let name = server.store_path().file_name().unwrap().to_str().unwrap();
    assert_eq!(value["store"], name);
    let rows = value["rows"].as_array().unwrap();
    let theme = rows
        .iter()
        .find(|row| row["section"] == "theme" && row["key"] == "name")
        .unwrap();
    assert_eq!(theme["value"], "tokyo-night");
    assert_eq!(theme["redacted"], false);
    for row in rows {
        let keys: Vec<&str> = row
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        for key in ["section", "key", "value", "source", "redacted"] {
            assert!(keys.contains(&key), "{key}");
        }
    }
    let shell = rows
        .iter()
        .find(|row| row["section"] == "workers" && row["key"] == "shell")
        .unwrap();
    assert_eq!(shell["redacted"], true);
    for leak in [
        "abc123",
        "/Users",
        server.store_path().to_str().unwrap(),
        server.global_path().to_str().unwrap(),
    ] {
        assert!(!reply.body.contains(leak), "{leak}");
    }
}
