#![allow(
    clippy::expect_used,
    reason = "integration test helpers fail the test by panicking"
)]

#[path = "serve_survival/harness.rs"]
mod harness;
#[path = "serve_survival/stubs.rs"]
mod stubs;

use harness::{run_case, Harness, Mode};

#[test]
fn serve_survival_claude_client_exit() {
    run_case(Harness::Claude, Mode::ClientExit);
}

#[test]
fn serve_survival_claude_restart() {
    run_case(Harness::Claude, Mode::Restart);
}

#[test]
fn serve_survival_claude_crash() {
    run_case(Harness::Claude, Mode::Crash);
}

#[test]
fn serve_survival_codex_client_exit() {
    run_case(Harness::Codex, Mode::ClientExit);
}

#[test]
fn serve_survival_codex_restart() {
    run_case(Harness::Codex, Mode::Restart);
}

#[test]
fn serve_survival_codex_crash() {
    run_case(Harness::Codex, Mode::Crash);
}

#[test]
fn serve_survival_agy_client_exit() {
    run_case(Harness::Agy, Mode::ClientExit);
}

#[test]
fn serve_survival_agy_restart() {
    run_case(Harness::Agy, Mode::Restart);
}

#[test]
fn serve_survival_agy_crash() {
    run_case(Harness::Agy, Mode::Crash);
}

#[test]
fn serve_survival_cursor_client_exit() {
    run_case(Harness::Cursor, Mode::ClientExit);
}

#[test]
fn serve_survival_cursor_restart() {
    run_case(Harness::Cursor, Mode::Restart);
}

#[test]
fn serve_survival_cursor_crash() {
    run_case(Harness::Cursor, Mode::Crash);
}

#[test]
fn serve_survival_opencode_client_exit() {
    run_case(Harness::Opencode, Mode::ClientExit);
}

#[test]
fn serve_survival_opencode_restart() {
    run_case(Harness::Opencode, Mode::Restart);
}

#[test]
fn serve_survival_opencode_crash() {
    run_case(Harness::Opencode, Mode::Crash);
}
