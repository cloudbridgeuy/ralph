#![allow(
    clippy::expect_used,
    reason = "helpers outside #[test] fns fail the test by panicking"
)]

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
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
  *) cat >/dev/null; printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"ok","total_cost_usd":0}'; exit 0;;
esac
while IFS= read -r line; do
  case "$line" in
    *'"type":"user"'*)
      printf '%s\n' "$line" >> "$D/turns.log"
      printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"STUBREPLY-ZK9Q"}]}}'
      printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}';;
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

    fn slave(&self) -> Stdio {
        Stdio::from(self.slave.try_clone().expect("slave"))
    }

    fn keys(&self) -> File {
        File::from(self.master.try_clone().expect("master"))
    }
}

fn strip_escapes(text: &str) -> String {
    let mut plain = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            plain.push(c);
        } else if chars.next_if_eq(&'[').is_some() {
            while chars.next_if(|c| !c.is_ascii_alphabetic()).is_some() {}
            chars.next();
        }
    }
    plain
}

struct Fixture {
    dir: tempfile::TempDir,
    serve: Child,
    socket: PathBuf,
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
        fs::read_to_string(self.root().join(name)).unwrap_or_default()
    }

    fn command(&self, args: &[&str]) -> Command {
        let root = self.root();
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

    fn start() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        for sub in ["bin", "home", "config", "repo", "store"] {
            fs::create_dir(root.join(sub)).expect("fixture dir");
        }
        let stub = root.join("bin/claude");
        fs::write(&stub, STUB).expect("stub");
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).expect("stub mode");
        let mut fixture = Self {
            dir,
            serve: Command::new("true").spawn().expect("placeholder"),
            socket: PathBuf::new(),
        };
        let log = |name: &str| File::create(fixture.root().join(name)).expect("log file");
        let (out, err) = (log("serve.out"), log("serve.err"));
        fixture.serve = fixture
            .command(&["serve", "--store", &fixture.store().to_string_lossy()])
            .stdout(out)
            .stderr(err)
            .spawn()
            .expect("spawn serve");
        let listening = fixture.wait_for("serve to listen", |f| {
            f.read("serve.err")
                .lines()
                .find_map(|line| line.split("listening on ").nth(1).map(str::to_string))
        });
        fixture.socket = PathBuf::from(listening);
        fixture
    }

    fn wait_for<T>(&self, what: &str, check: impl Fn(&Self) -> Option<T>) -> T {
        let end = Instant::now() + DEADLINE;
        loop {
            if let Some(found) = check(self) {
                return found;
            }
            assert!(
                Instant::now() < end,
                "timed out waiting for {what}\n{}",
                self.dump()
            );
            sleep(POLL);
        }
    }

    fn dump(&self) -> String {
        ["serve.out", "serve.err", "calls.log", "turns.log"]
            .iter()
            .map(|name| format!("--- {name}\n{}", self.read(name)))
            .collect()
    }

    fn client(&mut self, steps: &[(&str, &str)]) -> String {
        let socket = self.socket.to_string_lossy().into_owned();
        let pty = Pty::open();
        let output = pty.output.clone();
        let mut child = self
            .command(&["chat", "--connect", &socket])
            .stdin(pty.slave())
            .stdout(pty.slave())
            .stderr(pty.slave())
            .spawn()
            .expect("spawn client");
        let mut keys = pty.keys();
        self.wait_for("the client prompt", |f| {
            f.screen(&output).contains("main: idle").then_some(())
        });
        for (line, expect) in steps {
            let from = output.lock().map(|bytes| bytes.len()).unwrap_or_default();
            keys.write_all(format!("{line}\r").as_bytes())
                .expect("type line");
            self.wait_for(&format!("client output {expect:?} after {line:?}"), |f| {
                f.screen_from(&output, from).contains(expect).then_some(())
            });
        }
        keys.write_all(&[4]).expect("end of input");
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end && matches!(child.try_wait(), Ok(None)) {
            sleep(POLL);
        }
        let _ = child.kill();
        let _ = child.wait();
        self.screen(&output)
    }

    fn screen(&self, output: &Output) -> String {
        self.screen_from(output, 0)
    }

    fn screen_from(&self, output: &Output, from: usize) -> String {
        let bytes = output.lock().map(|bytes| bytes.clone()).unwrap_or_default();
        strip_escapes(&String::from_utf8_lossy(&bytes[from.min(bytes.len())..]))
    }

    fn stop_serve(&mut self) {
        let pid = self.serve.id().to_string();
        let _ = Command::new("kill")
            .args(["-TERM", &pid])
            .stderr(Stdio::null())
            .status();
        let end = Instant::now() + DEADLINE;
        while Instant::now() < end {
            if matches!(self.serve.try_wait(), Ok(Some(_))) {
                return;
            }
            sleep(POLL);
        }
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
        self.stop_serve();
        let _ = self.serve.kill();
        let _ = self.serve.wait();
        for pid in self.leftovers() {
            let _ = Command::new("kill")
                .args(["-KILL", &pid])
                .stderr(Stdio::null())
                .status();
        }
        if self.socket != Path::new("") {
            let _ = fs::remove_dir_all(self.socket_dir());
        }
    }
}

fn threads(fixture: &Fixture) -> Vec<String> {
    fs::read_dir(fixture.store().join("threads"))
        .map(|rows| {
            rows.filter_map(Result::ok)
                .map(|row| row.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn a_message_typed_over_connect_prints_the_stub_reply() {
    let mut fixture = Fixture::start();
    let output = fixture.client(&[("hello over the wire", REPLY)]);
    assert!(output.contains(REPLY), "{}", fixture.dump());
    assert!(fixture.read("turns.log").contains("hello over the wire"));
}

#[test]
fn a_drop_answered_no_leaves_the_thread() {
    let mut fixture = Fixture::start();
    fixture.client(&[("/thread open auth --new", "auth")]);
    let before = threads(&fixture);
    assert!(!before.is_empty(), "{}", fixture.dump());
    let turns = fixture.read("turns.log");
    let output = fixture.client(&[
        ("/thread drop auth", "[y/n]"),
        ("n", "cancelled, nothing sent"),
    ]);
    assert!(output.contains("Drop thread"), "{output}");
    assert_eq!(threads(&fixture), before);
    assert_eq!(fixture.read("turns.log"), turns);
}

#[test]
fn serve_removes_its_socket_directory_on_shutdown() {
    let mut fixture = Fixture::start();
    let dir = fixture.socket_dir().to_path_buf();
    assert!(dir.exists(), "{}", fixture.dump());
    fixture.stop_serve();
    fixture.wait_for("the socket directory to go", |_| {
        (!dir.exists()).then_some(())
    });
}
