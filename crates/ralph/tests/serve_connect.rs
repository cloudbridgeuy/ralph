#![allow(
    clippy::expect_used,
    reason = "helpers outside #[test] fns fail the test by panicking"
)]
use ralph_core::worker::{Report, INBOX_DIR};
use ralph_server::chat::serve_proto::VERSION;
use ralph_server::worker_mcp::Inbox;
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};
const REPLY: &str = "STUBREPLY-ZK9Q";
const DEADLINE: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(25);
const STUB: &str = r#"#!/bin/sh
D="$(dirname "$0")/.."
printf '%s\n' "$*" >> "$D/calls.log"
case " $* " in *" --version "*) printf '%s\n' "2.1.0 (Claude Code)"; exit 0;; esac
case " $* " in
  *"--input-format stream-json"*) ;;
  *) cat >/dev/null; printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"ok #t1:0"}]}}' '{"type":"result","subtype":"success","is_error":false,"result":"ok #t1:0","total_cost_usd":0}'; exit 0;;
esac
while IFS= read -r line; do
  case "$line" in
    *'"type":"control_response"'*)
      printf '%s\n' "$line" >> "$D/received.log"
      printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}';;
    *'"type":"user"'*)
      printf '%s\n' "$line" >> "$D/turns.log"
      printf '%s\n' "$$" >> "$D/turn.pids"
      case "$line" in *HALFWAY*) printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"HALFREPLY-ZK9Q\n```\ncode\n```"}]}}';; esac
      case "$line" in *THINKTURN*) printf '%s\n' '{"type":"assistant","message":{"id":"thinking-m","content":[{"type":"thinking","thinking":"","signature":"synthetic"}]}}' '{"type":"assistant","message":{"id":"thinking-m","content":[{"type":"thinking","thinking":"PRIVATE-THOUGHT-J7Q"}]}}';; esac
      case "$line" in *HOLDTURN*) while [ ! -e "$D/release" ]; do sleep 0.05; done;; esac
      case "$line" in *ASKTURN*) printf '%s\n' '{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"mcp__mcptools__execute","input":{"allowWrites":true}}}'; continue;; esac
      case "$line" in *SUBAGENT*) printf '%s\n' '{"type":"assistant","message":{"id":"sa1","content":[{"type":"tool_use","id":"ag1","name":"Agent","input":{"subagent_type":"evidence-collector","model":"haiku","description":"Check logs"}}]}}' '{"type":"assistant","parent_tool_use_id":"ag1","message":{"id":"sa2","content":[{"type":"text","text":"NESTED-SECRET-ZK9Q"},{"type":"tool_use","id":"rd1","name":"Read","input":{"file_path":"a.rs"}}]}}' '{"type":"user","parent_tool_use_id":"ag1","message":{"content":[{"type":"tool_result","tool_use_id":"rd1","content":"ok"}]}}' '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"ag1","content":"Checked 1 file"}]}}';; esac
      next=; case "$line" in *SUGGEST*) next='\nNext: /hold schedule:w1';; *NEXTSTEP*) next='\nNext step: push origin main';; *PICTURE*) next='\n\n![shot]('"$D"'/pic.png)\n\n![gone]('"$D"'/gone.png)';; esac
      cost=0; usage=; case "$line" in *"[send-it "*) usage=',"usage":{"input_tokens":1,"output_tokens":1}';; *COSTLY*) cost=0.25; usage=',"usage":{"input_tokens":62500,"output_tokens":0}';; esac
      case "$usage" in ?*) printf '%s\n' '{"type":"system","subtype":"init","session_id":"stub-session","model":"claude-opus-5-5"}';; esac
      printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"STUBREPLY-ZK9Q'"$next"'"}]}}'
      printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":'"$cost$usage"'}';;
  esac
done
"#;
type Output = Arc<Mutex<Vec<u8>>>;

struct Pty {
    master: OwnedFd,
    slave: OwnedFd,
    output: Output,
}

impl Pty {
    fn open() -> Self {
        let (mut master, mut slave) = (0, 0);
        let size = libc::winsize {
            ws_row: 40,
            ws_col: 160,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let rc = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &size as *const _ as *mut _,
            )
        };
        assert_eq!(rc, 0, "openpty failed");
        let (master, slave) =
            unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        let output = Output::default();
        let pump = (
            File::from(master.try_clone().expect("master")),
            File::from(master.try_clone().expect("master")),
        );
        let seen = output.clone();
        std::thread::spawn(move || {
            let (mut reader, mut writer) = pump;
            let mut chunk = [0u8; 4096];
            while let Ok(n) = reader.read(&mut chunk) {
                if n == 0 {
                    return;
                }
                if chunk[..n].windows(4).any(|w| w == b"\x1b[6n") {
                    let _ = writer.write_all(b"\x1b[40;1R");
                }
                if let Ok(mut bytes) = seen.lock() {
                    bytes.extend_from_slice(&chunk[..n]);
                }
            }
        });
        Self {
            master,
            slave,
            output,
        }
    }

    fn prompts(&self) -> bool {
        let mut modes = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::tcgetattr(self.slave.as_raw_fd(), &mut modes) };
        rc == 0 && modes.c_lflag & (libc::ICANON | libc::ISIG) == 0
    }

    fn slave(&self) -> Stdio {
        Stdio::from(self.slave.try_clone().expect("slave"))
    }

    fn attach(&self, command: &mut Command) {
        command
            .stdin(self.slave())
            .stdout(self.slave())
            .stderr(self.slave());
        // SAFETY: pre_exec runs only async-signal-safe syscalls (setsid, ioctl)
        // and reads errno with no heap allocation.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    fn keys(&self) -> File {
        File::from(self.master.try_clone().expect("master"))
    }
}

struct Reaped(Child);

impl Reaped {
    fn stop(&mut self) {
        if matches!(self.0.try_wait(), Ok(Some(_))) {
            return;
        }
        let pid = self.0.id().to_string();
        let _ = Command::new("kill")
            .args(["-TERM", &pid])
            .stderr(Stdio::null())
            .status();
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end && matches!(self.0.try_wait(), Ok(None)) {
            sleep(POLL);
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Reaped {
    fn drop(&mut self) {
        self.stop();
    }
}

fn listening_path(serve_err: &str) -> Option<PathBuf> {
    serve_err
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .find_map(|line| line.trim_end().split("listening on ").nth(1))
        .map(PathBuf::from)
}

fn removable_socket_dir(socket: &Path) -> Option<PathBuf> {
    let dir = socket.parent()?;
    let name = |path: &Path| {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
    };
    let run = dir.parent()?;
    let dot_ralph = run.parent()?;
    (name(dir)?.starts_with("serve-") && name(run)? == "run" && name(dot_ralph)? == ".ralph")
        .then(|| dir.to_path_buf())
}

fn command(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ralph"));
    command
        .args(args)
        .env_clear()
        .env("HOME", root.join("home"))
        .env("RALPH_CONFIG_DIR", root.join("config"))
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", root.join("bin").display()),
        )
        .env("TERM", "dumb")
        .env("LANG", "en_US.UTF-8")
        .current_dir(root.join("repo"));
    command
}

fn read(root: &Path, name: &str) -> String {
    fs::read_to_string(root.join(name)).unwrap_or_default()
}

fn dump(root: &Path) -> String {
    ["serve.out", "serve.err", "calls.log", "turns.log"]
        .iter()
        .map(|name| format!("--- {name}\n{}", read(root, name)))
        .collect()
}

fn wait_until<T>(what: &str, root: &Path, check: impl Fn() -> Option<T>) -> T {
    let end = Instant::now() + DEADLINE;
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(
            Instant::now() < end,
            "timed out waiting for {what}\n{}",
            dump(root)
        );
        sleep(POLL);
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    serve: Reaped,
    socket: PathBuf,
    connect: Option<String>,
}

impl Fixture {
    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn store(&self) -> PathBuf {
        self.root().join("store")
    }

    fn socket_dir(&self) -> &Path {
        self.socket.parent().unwrap_or(&self.socket)
    }

    fn read(&self, name: &str) -> String {
        read(self.root(), name)
    }

    fn turn_process(&self, text: &str) -> String {
        let turns = self.read("turns.log");
        let pids = self.read("turn.pids");
        let found = turns
            .lines()
            .zip(pids.lines())
            .find(|(line, _)| line.contains(text));
        found.map(|(_, pid)| pid.to_string()).unwrap_or_default()
    }

    fn start() -> Self {
        Self::start_with("")
    }

    fn start_with(config: &str) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        Self::prepare(dir.path(), config);
        Self::start_prepared(dir, &[])
    }

    fn prepare(root: &Path, config: &str) {
        for sub in ["bin", "home", "config", "repo", "store"] {
            fs::create_dir(root.join(sub)).expect("fixture dir");
        }
        fs::write(root.join("config/config.toml"), config).expect("config");
        let stub = root.join("bin/claude");
        fs::write(&stub, STUB).expect("stub");
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).expect("stub mode");
    }

    fn start_prepared(dir: tempfile::TempDir, extra: &[&str]) -> Self {
        let root = dir.path();
        let store = root.join("store");
        let serve = Reaped(
            command(root, &["serve", "--store", &store.to_string_lossy()])
                .args(extra)
                .stdout(File::create(root.join("serve.out")).expect("serve.out"))
                .stderr(File::create(root.join("serve.err")).expect("serve.err"))
                .spawn()
                .expect("spawn serve"),
        );
        let socket = wait_until("serve to listen", root, || {
            listening_path(&read(root, "serve.err"))
        });
        let connect = None;
        Self {
            dir,
            serve,
            socket,
            connect,
        }
    }

    fn wait_for<T>(&self, what: &str, check: impl Fn(&Self) -> Option<T>) -> T {
        wait_until(what, self.root(), || check(self))
    }

    fn attach(&self) -> (Reaped, Pty) {
        self.attach_as("dumb")
    }

    fn attach_as(&self, term: &str) -> (Reaped, Pty) {
        self.attach_with(Pty::open(), &[], &[("TERM", term)])
    }

    fn attach_with(&self, pty: Pty, args: &[&str], env: &[(&str, &str)]) -> (Reaped, Pty) {
        let socket = self.socket.to_string_lossy().into_owned();
        let socket = self.connect.clone().unwrap_or(socket);
        let output = pty.output.clone();
        let mut child = command(self.root(), &["chat", "--connect", &socket]);
        child.args(args).envs(env.iter().copied());
        pty.attach(&mut child);
        let child = Reaped(child.spawn().expect("spawn client"));
        self.wait_for("the client prompt", |f| {
            f.screen(&output).contains("main: ").then_some(())
        });
        (child, pty)
    }

    fn enter(&self, pty: &Pty, line: &str, expect: &str) {
        let ready = || matches!(line, "y" | "n") || pty.prompts();
        self.wait_for("the prompt", |_| ready().then_some(()));
        if line.is_empty() {
            sleep(editing::SETTLE);
        }
        let output = &pty.output;
        let from = output.lock().map(|bytes| bytes.len()).unwrap_or_default();
        pty.keys()
            .write_all(format!("{line}\r").as_bytes())
            .expect("type line");
        self.wait_for(&format!("client output {expect:?} after {line:?}"), |f| {
            f.screen_from(output, from).contains(expect).then_some(())
        });
    }

    fn client(&mut self, steps: &[(&str, &str)]) -> String {
        let (mut child, pty) = self.attach();
        for (line, expect) in steps {
            self.enter(&pty, line, expect);
        }
        pty.keys().write_all(&[4]).expect("end of input");
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end && matches!(child.0.try_wait(), Ok(None)) {
            sleep(POLL);
        }
        child.stop();
        self.screen(&pty.output)
    }

    fn frame(&self, body: Value) -> Value {
        self.frames(&[body]).remove(0)
    }

    fn frames(&self, bodies: &[Value]) -> Vec<Value> {
        let stream = UnixStream::connect(&self.socket).expect("connect");
        stream.set_read_timeout(Some(DEADLINE)).expect("timeout");
        let mut replies = BufReader::new(stream.try_clone().expect("stream"));
        let mut reply = |id: u64, body: &Value| {
            let frame = json!({"v": VERSION, "id": id, "body": body});
            writeln!(&stream, "{frame}").expect("write frame");
            loop {
                let mut line = String::new();
                replies.read_line(&mut line).expect("read frame");
                let got: Value = serde_json::from_str(&line).expect("frame");
                let kind = got["body"]["type"].as_str();
                let streamed = matches!(kind, Some("turn" | "notice" | "report" | "holding"));
                if got["id"] == id && !streamed {
                    return got["body"].clone();
                }
            }
        };
        reply(1, &json!({"type": "hello", "proto": VERSION}));
        (2..)
            .zip(bodies)
            .map(|(id, body)| reply(id, body))
            .collect()
    }

    fn talk_in_a_thread(&mut self) {
        self.client(&[
            ("/thread open auth --new", "thread auth is open"),
            ("/thread switch auth", "attached to"),
            ("talk about auth", REPLY),
        ]);
    }

    fn report(&self, store: &Path, worker: &str, text: &str) {
        let report: Report = serde_json::from_value(json!({
            "worker": worker, "at": "2026-01-01T00:00:00Z", "status": "done", "text": text
        }))
        .expect("report");
        Inbox::new(store.join(INBOX_DIR))
            .post(&report, 1)
            .expect("post report");
    }

    fn merged(&self) -> bool {
        let meta = threads(self)
            .iter()
            .map(|id| self.read(&format!("store/threads/{id}/thread.json")))
            .collect::<String>();
        meta.contains("\"merged\":{") || meta.contains("\"merged\": {")
    }

    fn screen(&self, output: &Output) -> String {
        self.screen_from(output, 0)
    }

    fn screen_from(&self, output: &Output, from: usize) -> String {
        let bytes = output.lock().map(|bytes| bytes.clone()).unwrap_or_default();
        vt::screen_text(&bytes[from.min(bytes.len())..])
    }

    fn visible(&self, output: &Output) -> String {
        let bytes = output.lock().map(|bytes| bytes.clone()).unwrap_or_default();
        vt::visible_text(&bytes)
    }

    fn leftovers(&self) -> Vec<String> {
        let table = Command::new("/bin/ps")
            .args(["-axo", "pid=,command="])
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
            .unwrap_or_default();
        let root = self.root().to_string_lossy().into_owned();
        table
            .lines()
            .filter(|line| line.contains(&root))
            .filter_map(|line| line.split_whitespace().next().map(str::to_string))
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.serve.stop();
        for pid in self.leftovers() {
            let _ = Command::new("kill")
                .args(["-KILL", &pid])
                .stderr(Stdio::null())
                .status();
        }
        if let Some(dir) = removable_socket_dir(&self.socket) {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

fn threads(fixture: &Fixture) -> Vec<String> {
    fs::read_dir(fixture.store().join("threads"))
        .map(|rows| {
            rows.filter_map(Result::ok)
                .filter(|row| row.path().is_dir())
                .map(|row| row.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn only_a_serve_directory_inside_dot_ralph_run_may_be_removed() {
    let home = Path::new("/home/u");
    let socket = |path: &str| home.join(path);
    assert_eq!(
        removable_socket_dir(&socket(".ralph/run/serve-0a1b2c3d4e5f/serve.sock")),
        Some(socket(".ralph/run/serve-0a1b2c3d4e5f"))
    );
    for refused in [
        "",
        ".ralph/run/serve.sock",
        ".ralph/serve.sock",
        ".ralph/run/serve-0a1b2c3d4e5f",
        ".ralph/ru",
        "run/serve-0a1b2c3d4e5f/serve.sock",
        ".ralph/other/serve-0a1b2c3d4e5f/serve.sock",
        ".ralph/run/other-0a1b2c3d4e5f/serve.sock",
    ] {
        assert_eq!(removable_socket_dir(&socket(refused)), None, "{refused}");
    }
    assert_eq!(removable_socket_dir(Path::new("")), None);
}

#[test]
fn an_unfinished_listening_line_is_not_a_socket_path() {
    assert_eq!(
        listening_path("ralph serve: listening on /a/b/serve.so"),
        None
    );
    assert_eq!(
        listening_path("warn\nralph serve: listening on /a/b/serve.sock\n"),
        Some(PathBuf::from("/a/b/serve.sock"))
    );
}

#[test]
fn a_message_typed_over_connect_prints_the_stub_reply() {
    let mut fixture = Fixture::start();
    let output = fixture.client(&[("hello over the wire", REPLY)]);
    assert!(output.contains(REPLY), "{}", dump(fixture.root()));
    assert!(fixture.read("turns.log").contains("hello over the wire"));
}

#[test]
fn a_drop_answered_no_leaves_the_thread() {
    let mut fixture = Fixture::start();
    fixture.client(&[("/thread open auth --new", "thread auth is open")]);
    let before = threads(&fixture);
    assert!(!before.is_empty(), "{}", dump(fixture.root()));
    let output = fixture.client(&[
        ("/thread drop auth", "[y/n]"),
        ("n", "cancelled, nothing sent"),
        ("sync after the drop", REPLY),
    ]);
    assert!(output.contains("Drop thread"), "{output}");
    assert_eq!(threads(&fixture), before, "{}", dump(fixture.root()));
    let turns = fixture.read("turns.log");
    assert_eq!(turns.lines().count(), 1, "{turns}");
    assert!(turns.contains("sync after the drop"), "{turns}");
}

#[test]
fn serve_removes_its_socket_directory_on_shutdown() {
    let mut fixture = Fixture::start();
    let dir = fixture.socket_dir().to_path_buf();
    assert!(dir.exists(), "{}", dump(fixture.root()));
    fixture.serve.stop();
    fixture.wait_for("the socket directory to go", |_| {
        (!dir.exists()).then_some(())
    });
}

#[test]
fn a_drop_request_without_the_persons_yes_is_refused_by_serve() {
    let mut fixture = Fixture::start();
    fixture.client(&[("/thread open auth --new", "thread auth is open")]);
    let before = threads(&fixture);
    let reply = fixture.frame(json!({
        "type": "thread", "op": "drop", "name": "auth", "consent": "No"
    }));
    assert_eq!(reply["type"], "error", "{reply}");
    assert_eq!(threads(&fixture), before);
    assert_eq!(before.len(), 1);
}

#[test]
fn a_merge_request_without_the_persons_yes_is_refused_by_serve() {
    let mut fixture = Fixture::start();
    fixture.talk_in_a_thread();
    let reply = fixture.frame(json!({
        "type": "thread", "op": "merge", "name": "auth", "view": false, "consent": "No"
    }));
    assert_eq!(reply["type"], "error", "{reply}");
    assert!(!fixture.merged());
}

#[test]
fn a_merge_preview_needs_no_yes() {
    let mut fixture = Fixture::start();
    fixture.talk_in_a_thread();
    let reply = fixture.frame(json!({
        "type": "thread", "op": "merge", "name": "auth", "view": true, "consent": "No"
    }));
    assert_eq!(reply["type"], "done", "{reply}");
}

#[test]
fn a_drop_answered_yes_removes_the_thread() {
    let mut fixture = Fixture::start();
    fixture.client(&[("/thread open auth --new", "thread auth is open")]);
    assert_eq!(threads(&fixture).len(), 1, "{}", dump(fixture.root()));
    fixture.client(&[("/thread drop auth", "[y/n]"), ("y", "dropped")]);
    assert_eq!(threads(&fixture), Vec::<String>::new());
}

#[test]
fn a_merge_answered_yes_merges_the_thread() {
    let mut fixture = Fixture::start();
    fixture.talk_in_a_thread();
    fixture.client(&[
        ("/thread merge auth", "[y/n]"),
        ("y", "merged auth (t1) into main"),
    ]);
    assert!(fixture.merged(), "{}", dump(fixture.root()));
}

#[test]
fn the_merge_question_over_connect_names_the_thread_and_its_id() {
    let mut fixture = Fixture::start();
    fixture.talk_in_a_thread();
    fixture.client(&[("/thread merge auth", "merge auth (t1) into main?")]);
}

fn typed(thread: Option<&str>, line: &str) -> Value {
    json!({"type": "command", "thread": thread, "line": line, "width": 80})
}

#[test]
fn inbox_list_over_connect_shows_the_attached_sessions_reports() {
    let mut fixture = Fixture::start();
    fixture.client(&[("/thread open auth --new", "thread auth is open")]);
    let id = threads(&fixture).remove(0);
    fixture.report(&fixture.store(), "main-worker", "for main");
    let side = fixture.store().join("threads").join(id);
    fixture.report(&side, "side-worker", "for auth");
    for (thread, own, other) in [
        (None, "main-worker", "side-worker"),
        (Some("auth"), "side-worker", "main-worker"),
    ] {
        let reply = fixture.frame(typed(thread, "/inbox list"));
        let text = reply["text"].as_str().unwrap_or_default();
        assert!(text.contains(own), "{thread:?} {reply}");
        assert!(!text.contains(other), "{thread:?} {reply}");
    }
    let listed = fixture.frame(typed(None, "/thread ls"));
    let text = listed["text"].as_str().unwrap_or_default();
    assert!(text.contains("auth"), "{listed}");
}

#[test]
fn stage_add_over_connect_is_written_to_memory() {
    let mut fixture = Fixture::start();
    let before = fixture.read("turns.log");
    fixture.frame(typed(None, "/stage add owed call the bank"));
    let memory = walk(&fixture.store());
    assert!(
        memory.contains("/stage add owed call the bank\\nResult: "),
        "{memory}"
    );
    let output = fixture.client(&[
        ("/stage add owed pay the rent", "s2 added"),
        ("/stage", "pay the rent"),
    ]);
    assert!(output.contains("call the bank"), "{output}");
    assert_eq!(fixture.read("turns.log"), before);
}

fn walk(dir: &Path) -> String {
    fs::read_dir(dir)
        .map(|rows| {
            rows.filter_map(Result::ok)
                .map(|row| match row.path().is_dir() {
                    true => walk(&row.path()),
                    false => fs::read_to_string(row.path()).unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn a_command_that_needs_the_terminal_is_refused_by_serve() {
    let mut fixture = Fixture::start();
    fixture.client(&[("/thread open auth --new", "thread auth is open")]);
    for line in [
        "/help",
        "/view x.md",
        "/nudge w1",
        "hello",
        "/thread drop auth",
    ] {
        let reply = fixture.frame(typed(None, line));
        let refusal = format!("{line} is not served over --connect");
        assert_eq!(
            reply,
            json!({"type": "error", "message": refusal}),
            "{line}"
        );
    }
    assert_eq!(threads(&fixture).len(), 1);
    assert_eq!(fixture.read("turns.log"), "");
}

#[test]
fn an_oversize_command_reply_is_an_error_and_keeps_the_connection() {
    let fixture = Fixture::start();
    fixture.report(&fixture.store(), "big-worker", &"word ".repeat(300_000));
    let peek = typed(None, "/inbox peek 1");
    let replies = fixture.frames(&[peek, typed(None, "/inbox list")]);
    assert_eq!(replies[0]["type"], "error", "{}", replies[0]);
    assert_eq!(replies[1]["type"], "screen", "{}", replies[1]);
}

#[test]
fn a_command_that_needs_the_busy_slot_does_not_run_during_a_turn() {
    let fixture = Fixture::start();
    let add = typed(None, "/stage add owed call the bank");
    let (refused, memory) = std::thread::scope(|scope| {
        let turn = json!({"type": "send", "target": "attached", "text": "HOLDTURN"});
        let turn = scope.spawn(|| fixture.frame(turn));
        fixture.wait_for("the turn to start", |f| {
            f.read("turns.log").contains("HOLDTURN").then_some(())
        });
        let seen = (fixture.frame(add.clone()), walk(&fixture.store()));
        fs::write(fixture.root().join("release"), "").expect("release");
        turn.join().expect("turn");
        seen
    });
    assert!(!memory.contains("call the bank"), "{memory}");
    assert_eq!(refused, json!({"type": "error", "message": "main is busy"}));
    let added = fixture.wait_for("the turn to end", |f| {
        let reply = f.frame(add.clone());
        (reply["type"] == "screen").then_some(reply)
    });
    let text = added["text"].as_str().unwrap_or_default();
    assert!(text.contains("s1 added"), "{added}");
}

#[test]
fn workers_costs_over_connect_prints_the_cost_table() {
    let mut fixture = Fixture::start();
    let row = json!({
        "kind": "nap", "harness": "claude", "model": "hermetic-model-7", "cost_usd": 0.5,
        "input_tokens": 1, "output_tokens": 2, "cache_creation_input_tokens": 0,
        "cache_read_input_tokens": 0, "at": "2026-01-01T00:00:00Z"
    });
    let ledger = fixture.root().join("config/usage.jsonl");
    fs::write(ledger, format!("{row}\n")).expect("ledger");
    let reply = fixture.frame(typed(None, "/workers costs"));
    let text = reply["text"].as_str().unwrap_or_default();
    assert!(text.contains("hermetic-model-7"), "{reply}");
    fixture.client(&[
        ("/workers", "No live workers."),
        ("/workers costs", "hermetic-model-7"),
    ]);
    assert_eq!(fixture.read("turns.log"), "");
}

#[test]
fn config_over_connect_prints_the_config_of_serve() {
    let fixture = Fixture::start();
    let config = fixture.root().join("config/config.toml");
    fs::write(&config, "[chat]\nname = \"served-name\"\n").expect("config");
    let reply = fixture.frame(typed(None, "/config"));
    let text = reply["text"].as_str().unwrap_or_default();
    assert!(text.contains("served-name"), "{reply}");
    assert!(
        text.contains(&*fixture.store().to_string_lossy()),
        "{reply}"
    );
}

#[test]
fn serve_reports_disabled_nap_once_per_opened_session() {
    let mut fixture = Fixture::start_with("[nap]\nharness = 'opencode'\n");
    let note = "nap.harness opencode has no one-shot pass; nap is off";
    assert!(!fixture.client(&[]).contains(note));
    assert!(!fixture.read("serve.out").contains(note));
    let stderr = fixture.read("serve.err");
    assert_eq!(stderr.matches(note).count(), 1, "{stderr}");
}

#[test]
fn a_direct_message_to_an_unknown_worker_is_answered_by_serve() {
    let fixture = Fixture::start();
    let reply = fixture.frame(typed(None, "@w1 hi"));
    let text = reply["text"].as_str().unwrap_or_default();
    assert!(text.contains("no workers running"), "{reply}");
    assert_eq!(fixture.read("turns.log"), "");
}

#[test]
fn a_malformed_workers_command_over_connect_starts_no_turn() {
    let mut fixture = Fixture::start();
    fixture.client(&[
        ("/workers a b", "Usage: /workers"),
        ("/workers costs bogus", "Usage: /workers"),
        ("sync after the usage", REPLY),
    ]);
    let turns = fixture.read("turns.log");
    assert_eq!(turns.lines().count(), 1, "{turns}");
}

#[test]
fn shell_cells_over_connect_run_on_the_client() {
    let mut fixture = Fixture::start();
    let screen = fixture.client(&[
        ("!!echo LOCAL$((40+2))", "LOCAL42"),
        ("!echo SENT$((40+3))", REPLY),
        ("!echo SENT$((40+4))", REPLY),
    ]);
    let turns = fixture.read("turns.log");
    let has = ["LOCAL42", "SENT43", "SENT44"].map(|text| turns.matches(text).count() > 0);
    assert_eq!(
        (turns.lines().count(), has),
        (2, [false, true, true]),
        "{turns}\n{screen}"
    );
}

#[test]
fn the_screen_commands_over_connect_run_on_the_client() {
    let mut fixture = Fixture::start();
    fs::write(fixture.root().join("repo/note.md"), "VIEWED-TEXT").expect("note");
    let screen = fixture.client(&[
        ("/help", "Topics: /help <command>"),
        ("/view note.md", "VIEWED-TEXT"),
        ("hello", REPLY),
        ("/rerender", REPLY),
    ]);
    let store = fixture.store().canonicalize().expect("store path");
    let store = format!("Store: {}", store.display());
    assert!(screen.contains(&store), "{store}\n{screen}");
    assert_eq!(fixture.read("turns.log").lines().count(), 1);
}

fn inbox(line: &str) -> Value {
    json!({"type": "inbox", "thread": null, "line": line})
}

fn shows(text: &str) -> Value {
    json!({"type": "screen", "text": text, "styled": text})
}

fn turn_done() -> Value {
    json!({"type": "turn_done"})
}

impl Fixture {
    fn with_two_reports() -> Self {
        let fixture = Self::start();
        fixture.report(&fixture.store(), "w1", "FIRST-REPORT");
        fixture.report(&fixture.store(), "w2", "SECOND-REPORT");
        fixture
    }

    fn queue(&self) -> [bool; 2] {
        let listed = self.frame(typed(None, "/inbox list")).to_string();
        ["w1", "w2"].map(|worker| listed.contains(worker))
    }

    fn turns(&self) -> Vec<[bool; 2]> {
        self.read("turns.log")
            .lines()
            .map(|turn| ["FIRST-REPORT", "SECOND-REPORT"].map(|text| turn.contains(text)))
            .collect()
    }
}

#[test]
fn reading_the_inbox_runs_one_turn_and_marks_the_reports_read() {
    let fixture = Fixture::with_two_reports();
    assert_eq!(fixture.frame(inbox("/inbox")), turn_done());
    assert_eq!(fixture.turns(), [[true, true]]);
    assert_eq!(fixture.queue(), [false, false]);
    let empty = fixture.frame(inbox("/inbox"));
    assert_eq!(empty, shows("No unread reports."));
    assert_eq!(fixture.turns().len(), 1);
}

#[test]
fn inbox_next_reads_the_oldest_report() {
    let fixture = Fixture::with_two_reports();
    assert_eq!(fixture.frame(inbox("/inbox next")), turn_done());
    assert_eq!(fixture.turns(), [[true, false]]);
    assert_eq!(fixture.queue(), [false, true]);
}

#[test]
fn inbox_n_reads_only_that_report() {
    let fixture = Fixture::with_two_reports();
    let unknown = fixture.frame(inbox("/inbox 9"));
    assert_eq!(unknown, shows("No report 9. /inbox list shows the queue."));
    assert_eq!(fixture.turns().len(), 0);
    assert_eq!(fixture.queue(), [true, true]);
    assert_eq!(fixture.frame(inbox("/inbox 2")), turn_done());
    assert_eq!(fixture.turns(), [[false, true]]);
    assert_eq!(fixture.queue(), [true, false]);
}

#[test]
fn reading_the_inbox_of_a_busy_session_is_refused() {
    let fixture = Fixture::with_two_reports();
    let busy = json!({"type": "error", "message": "main is busy"});
    std::thread::scope(|scope| {
        let turn = json!({"type": "send", "target": "attached", "text": "HOLDTURN"});
        let turn = scope.spawn(|| fixture.frame(turn));
        fixture.wait_for("the turn to start", |f| {
            f.read("turns.log").contains("HOLDTURN").then_some(())
        });
        let refused = ["/inbox", ""].map(|line| fixture.frame(inbox(line)));
        let queue = fixture.queue();
        fs::write(fixture.root().join("release"), "").expect("release");
        turn.join().expect("turn");
        assert_eq!(refused, [busy.clone(), busy]);
        assert_eq!(queue, [true, true]);
    });
    assert_eq!(fixture.turns().len(), 1);
}

#[test]
fn an_empty_line_with_unread_reports_reads_the_inbox_once() {
    let mut fixture = Fixture::with_two_reports();
    assert_eq!(fixture.frame(inbox("")), turn_done());
    assert_eq!(fixture.frame(inbox("")), shows(""));
    assert_eq!(fixture.turns(), [[true, true]]);
    fixture.report(&fixture.store(), "w1", "FIRST-REPORT");
    let screen = fixture.client(&[("", REPLY), ("", "\n"), ("/inbox", "No unread reports.")]);
    assert_eq!(screen.matches(REPLY).count(), 1, "{screen}");
    assert_eq!(fixture.turns(), [[true, true], [true, false]]);
}

#[test]
fn an_empty_line_with_nothing_unread_starts_no_turn() {
    let fixture = Fixture::start();
    assert_eq!(fixture.frame(inbox(" ")), shows(""));
    assert_eq!(fixture.read("turns.log"), "");
}

#[test]
fn an_empty_line_sends_the_phrase_that_the_config_of_serve_sets() {
    let config = "[chat]\nempty_submit = \"inbox-first\"\nempty_prompt = \"GO-ON\"\n";
    let fixture = Fixture::start_with(config);
    fixture.report(&fixture.store(), "w1", "FIRST-REPORT");
    assert_eq!(fixture.frame(inbox("")), turn_done());
    assert_eq!(fixture.frame(inbox("")), turn_done());
    assert_eq!(fixture.turns(), [[true, false], [false, false]]);
    assert_eq!(fixture.read("turns.log").matches("GO-ON").count(), 1);
}

#[test]
fn an_inbox_request_for_an_unknown_thread_leaves_mains_reports() {
    let fixture = Fixture::with_two_reports();
    let to_gone = |mut body: Value| {
        body["thread"] = json!("gone");
        fixture.frame(body)
    };
    let refused =
        fixture.frame(json!({"type": "send", "target": {"thread": "gone"}, "text": "hi"}));
    assert_eq!(to_gone(inbox("/inbox")), refused);
    assert_eq!(fixture.queue(), [true, true]);
    assert_eq!(fixture.turns().len(), 0);
}

#[test]
fn an_inbox_request_runs_only_an_inbox_line() {
    let fixture = Fixture::start();
    for line in ["hello", "/stage add owed x", "/hold"] {
        let message = format!("{line} is not served over --connect");
        let refusal = json!({"type": "error", "message": message});
        assert_eq!(fixture.frame(inbox(line)), refusal);
    }
    assert_eq!(fixture.read("turns.log"), "");
}

#[path = "serve_connect/closed_at_start.rs"]
mod closed_at_start;
#[path = "serve_connect/cross_host.rs"]
mod cross_host;
#[path = "serve_connect/display.rs"]
mod display;
#[path = "serve_connect/drop_all.rs"]
mod drop_all;
#[path = "serve_connect/early.rs"]
mod early;
#[path = "serve_connect/editing.rs"]
mod editing;
#[path = "serve_connect/hold.rs"]
mod hold;
#[path = "serve_connect/kept_questions.rs"]
mod kept_questions;
#[path = "serve_connect/log.rs"]
mod log;
#[path = "serve_connect/one_key.rs"]
mod one_key;
#[path = "serve_connect/output_pane.rs"]
mod output_pane;
#[path = "serve_connect/pane_lifecycle.rs"]
mod pane_lifecycle;
#[path = "serve_connect/pane_routing.rs"]
mod pane_routing;
#[path = "serve_connect/partial.rs"]
mod partial;
#[path = "serve_connect/prompt_pane.rs"]
mod prompt_pane;
#[path = "serve_connect/rebind.rs"]
mod rebind;
#[path = "serve_connect/tcp.rs"]
mod tcp;
#[path = "serve_connect/thinking.rs"]
mod thinking;
#[path = "serve_connect/thread_ls.rs"]
mod thread_ls;
#[path = "serve_connect/typing.rs"]
mod typing;
#[path = "serve_connect/vt.rs"]
mod vt;
