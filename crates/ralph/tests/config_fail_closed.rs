#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "integration test helpers fail the test by panicking"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

const WAIT_LIMIT: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_millis(25);

struct Env {
    _dir: tempfile::TempDir,
    home: PathBuf,
    config_dir: PathBuf,
    store: PathBuf,
    repo: PathBuf,
}

impl Env {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let config_dir = dir.path().join("config");
        let store = dir.path().join("store");
        let repo = dir.path().join("repo");
        for path in [&home, &config_dir, &store, &repo] {
            fs::create_dir_all(path).unwrap();
        }
        Self {
            _dir: dir,
            home,
            config_dir,
            store,
            repo,
        }
    }

    fn write_global(&self, content: &str) -> PathBuf {
        let path = self.config_dir.join("config.toml");
        fs::write(&path, content).unwrap();
        path
    }

    fn write_store(&self, content: &str) -> PathBuf {
        let path = self.store.join("config.toml");
        fs::write(&path, content).unwrap();
        path
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ralph"));
        cmd.args(args)
            .env_clear()
            .env("HOME", &self.home)
            .env("RALPH_CONFIG_DIR", &self.config_dir)
            .env("PATH", "/usr/bin:/bin")
            .env("TERM", "dumb")
            .env("LANG", "en_US.UTF-8")
            .current_dir(&self.repo)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }
}

fn run_bounded(mut cmd: Command) -> Output {
    let mut child = cmd.spawn().expect("spawn ralph");
    let deadline = Instant::now() + WAIT_LIMIT;
    loop {
        if child.try_wait().expect("poll child").is_some() {
            return child.wait_with_output().expect("collect child output");
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let output = child.wait_with_output().expect("collect killed output");
            let stderr = String::from_utf8_lossy(&output.stderr);
            panic!("ralph did not exit within {WAIT_LIMIT:?}; stderr:\n{stderr}");
        }
        sleep(POLL);
    }
}

fn assert_failed_naming(output: &Output, expected_path: &Path) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "expected non-zero exit, got {:?}; stderr:\n{stderr}",
        output.status
    );
    let name = expected_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    assert!(
        stderr.contains(name),
        "expected stderr to name {name}, got:\n{stderr}"
    );
}

#[test]
fn ralph_chat_exits_nonzero_on_broken_global_or_store_config() {
    let env = Env::new();
    let global = env
        .write_global("[chat.claude]\npermission_mode = \"plan\"\n[chat]\nwrap_width = \"wide\"\n");
    let store_arg = env.store.to_string_lossy().into_owned();
    let out = run_bounded(env.command(&["chat", "--store", &store_arg]));
    assert_failed_naming(&out, &global);

    env.write_global("[chat]\npermissions = \"yolo\"\n");
    let store_cfg = env.write_store("[chat]\npermissions = \"ask\"\nwrap_width = \"wide\"\n");
    let out = run_bounded(env.command(&["chat", "--store", &store_arg]));
    assert_failed_naming(&out, &store_cfg);
}

#[test]
fn ralph_serve_exits_nonzero_on_broken_global_or_store_config() {
    let env = Env::new();
    let global = env
        .write_global("[chat.claude]\npermission_mode = \"plan\"\n[chat]\nwrap_width = \"wide\"\n");
    let store_arg = env.store.to_string_lossy().into_owned();
    let out = run_bounded(env.command(&["serve", "--store", &store_arg]));
    assert_failed_naming(&out, &global);

    env.write_global("[chat]\npermissions = \"yolo\"\n");
    let store_cfg = env.write_store("[chat]\npermissions = \"ask\"\nwrap_width = \"wide\"\n");
    let out = run_bounded(env.command(&["serve", "--store", &store_arg]));
    assert_failed_naming(&out, &store_cfg);
}

#[test]
fn ralph_chat_mcp_exits_nonzero_on_broken_global_or_store_config() {
    let env = Env::new();
    let global =
        env.write_global("[chat.capabilities]\nworkers = false\n[chat]\nwrap_width = \"wide\"\n");
    let store_arg = env.store.to_string_lossy().into_owned();
    let sock = env.store.join("chat.sock");
    let sock_arg = sock.to_string_lossy().into_owned();
    let out = run_bounded(env.command(&["chat-mcp", "--store", &store_arg, "--socket", &sock_arg]));
    assert_failed_naming(&out, &global);

    env.write_global("[chat.capabilities]\nworkers = true\n");
    let store_cfg =
        env.write_store("[chat.capabilities]\nworkers = false\n[chat]\nwrap_width = \"wide\"\n");
    let out = run_bounded(env.command(&["chat-mcp", "--store", &store_arg, "--socket", &sock_arg]));
    assert_failed_naming(&out, &store_cfg);
}

#[test]
fn ralph_chat_connect_exits_nonzero_on_broken_global_config() {
    let env = Env::new();
    let global = env.write_global("[chat]\nwrap_width = \"wide\"\n");
    let missing_sock = env.store.join("missing.sock");
    let sock_arg = missing_sock.to_string_lossy().into_owned();
    let out = run_bounded(env.command(&["chat", "--connect", &sock_arg]));
    assert_failed_naming(&out, &global);
}

#[test]
fn ralph_chat_nap_refuses_broken_store_config() {
    let env = Env::new();
    env.write_global("[nap]\nharness = \"claude\"\n");
    let store_cfg = env.write_store("[chat]\nwrap_width = \"wide\"\n");
    let store_arg = env.store.to_string_lossy().into_owned();
    let out = run_bounded(env.command(&["chat-nap", "--store", &store_arg]));
    assert_failed_naming(&out, &store_cfg);
}

#[test]
fn ralph_chat_tag_skips_pass_on_broken_store_config() {
    let env = Env::new();
    env.write_global("[chat]\ntag_entries = false\n");
    env.write_store("[chat]\nwrap_width = \"wide\"\n");
    let store_arg = env.store.to_string_lossy().into_owned();
    let out = run_bounded(env.command(&["chat-tag", "--store", &store_arg]));
    assert!(
        out.status.success(),
        "chat-tag should skip cleanly on broken store config; stderr:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!env.store.join("tags.jsonl").exists());
}
