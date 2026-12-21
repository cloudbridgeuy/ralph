use crate::stubs::{install_all, pid_alive, OpencodeStub};
use ralph_core::worker::{HandoffFiles, OpencodeModel, OpencodeSpawn, SpawnRequest, WorkerMarkers};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DEADLINE: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(25);
const WORKER_ID: &str = "w1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Harness {
    Claude,
    Codex,
    Agy,
    Cursor,
    Opencode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    ClientExit,
    Restart,
    Crash,
}

impl Harness {
    fn tag(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Agy => "agy",
            Self::Cursor => "cursor",
            Self::Opencode => "opencode",
        }
    }

    fn files(self, store: &Path) -> HandoffFiles {
        match self {
            Self::Claude => HandoffFiles::claude(store, WORKER_ID),
            Self::Codex => HandoffFiles::codex(store, WORKER_ID),
            Self::Agy => HandoffFiles::agy(store, WORKER_ID),
            Self::Cursor => HandoffFiles::cursor(store, WORKER_ID),
            Self::Opencode => HandoffFiles::opencode(store, WORKER_ID),
        }
    }

    fn long_lived(self) -> bool {
        !matches!(self, Self::Cursor)
    }

    fn pids_file(self) -> String {
        format!("{}.pids", self.tag())
    }

    fn prompts_log(self) -> String {
        format!("{}-prompts.log", self.tag())
    }
}

struct Pty {
    master: OwnedFd,
    slave: OwnedFd,
    output: Arc<Mutex<Vec<u8>>>,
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
        // SAFETY: openpty takes valid pointers to stack integers and winsize.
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
        // SAFETY: master and slave are freshly allocated fds returned by openpty.
        let (master, slave) =
            unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        let output = Arc::new(Mutex::new(Vec::new()));
        let mut reader = File::from(master.try_clone().expect("master read"));
        let mut writer = File::from(master.try_clone().expect("master write"));
        let seen = Arc::clone(&output);
        std::thread::spawn(move || {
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

    fn attach(&self, command: &mut Command) {
        let slave_in = Stdio::from(self.slave.try_clone().expect("slave in"));
        let slave_out = Stdio::from(self.slave.try_clone().expect("slave out"));
        let slave_err = Stdio::from(self.slave.try_clone().expect("slave err"));
        command.stdin(slave_in).stdout(slave_out).stderr(slave_err);
        // SAFETY: pre_exec runs only async-signal-safe syscalls (setsid, ioctl).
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
        File::from(self.master.try_clone().expect("master keys"))
    }

    fn text(&self) -> String {
        let bytes = self.output.lock().map(|b| b.clone()).unwrap_or_default();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("--- client screen\n{:?}", self.text());
        }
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
        let end = Instant::now() + Duration::from_secs(10);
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

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn ralph_command(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ralph"));
    command
        .args(args)
        .env_clear()
        .env("HOME", root.join("home"))
        .env("TMPDIR", root.join("tmp"))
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

struct SurvivalFixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    serve: Reaped,
    socket: PathBuf,
    _opencode: Option<OpencodeStub>,
    boot: u32,
}

impl SurvivalFixture {
    fn start(harness: Harness) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().canonicalize().expect("canonical root");
        for sub in ["bin", "home", "config", "repo", "store/inbox", "tmp"] {
            fs::create_dir_all(root.join(sub)).expect("fixture subdir");
        }
        fs::write(
            root.join("config/config.toml"),
            "[workers]\nshell = \"none\"\n\n[claude]\npermissions = \"yolo\"\n\n[codex]\npermissions = \"yolo\"\n\n[agy]\npermissions = \"yolo\"\n\n[cursor]\npermissions = \"yolo\"\n\n[opencode]\npermissions = \"yolo\"\n",
        )
        .expect("config.toml");
        fs::write(root.join("home/.claude.json"), "{}").expect("claude.json");
        install_all(&root);
        let opencode = (harness == Harness::Opencode).then(|| OpencodeStub::start(root.clone()));
        let (serve, socket) = Self::spawn_serve(&root, 1);
        Self {
            _dir: dir,
            root,
            serve,
            socket,
            _opencode: opencode,
            boot: 1,
        }
    }

    fn spawn_serve(root: &Path, boot: u32) -> (Reaped, PathBuf) {
        let store = root.join("store");
        let err_name = format!("serve-{boot}.err");
        let out_name = format!("serve-{boot}.out");
        let serve = Reaped(
            ralph_command(root, &["serve", "--store", &store.to_string_lossy()])
                .stdout(File::create(root.join(&out_name)).expect("serve.out"))
                .stderr(File::create(root.join(&err_name)).expect("serve.err"))
                .spawn()
                .expect("spawn serve"),
        );
        let socket = wait_until("serve to listen", root, || {
            let err = fs::read_to_string(root.join(&err_name)).unwrap_or_default();
            listening_path(&err)
        });
        (serve, socket)
    }

    fn store(&self) -> PathBuf {
        self.root.join("store")
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.root.join(name)).unwrap_or_default()
    }

    fn pids(&self, harness: Harness) -> Vec<u32> {
        self.read(&harness.pids_file())
            .lines()
            .filter_map(|line| line.trim().parse::<u32>().ok())
            .collect()
    }

    fn spawn_worker(&self, harness: Harness) {
        let store = self.store();
        let files = harness.files(&store);
        if let Some(parent) = files.spawn.parent() {
            fs::create_dir_all(parent).expect("spawn dir");
        }
        let body = match harness {
            Harness::Opencode => OpencodeSpawn {
                worktree: self.root.join("repo"),
                inbox: store.join("inbox"),
                model: "stub/model"
                    .parse::<OpencodeModel>()
                    .expect("opencode model"),
                task: "INIT-PROMPT".to_string(),
                at: now_secs(),
                snapshots: false,
            }
            .render(),
            _ => serde_json::to_string(&SpawnRequest {
                worktree: self.root.join("repo"),
                exe: PathBuf::from(env!("CARGO_BIN_EXE_ralph")),
                inbox: store.join("inbox"),
                task: "INIT-PROMPT".to_string(),
                at: now_secs(),
                snapshots: false,
                model: None,
                scheduled: false,
            })
            .expect("spawn request json"),
        };
        fs::write(&files.spawn, body).expect("write spawn file");
        let ready = WorkerMarkers::new(&store, WORKER_ID).ready;
        wait_until("worker ready", &self.root, || {
            if let Ok(err) = fs::read_to_string(&files.error) {
                panic!("worker spawn failed for {}: {err}", harness.tag());
            }
            ready.exists().then_some(())
        });
        wait_until("initial prompt delivered", &self.root, || {
            self.read(&harness.prompts_log())
                .contains("INIT-PROMPT")
                .then_some(())
        });
        wait_until("session record persisted", &self.root, || {
            files.session.exists().then_some(())
        });
        if harness == Harness::Cursor {
            wait_until("cursor session_id recorded", &self.root, || {
                fs::read_to_string(&files.session)
                    .ok()
                    .filter(|text| text.contains("cursor-s1"))
                    .map(|_| ())
            });
        }
    }

    fn connect_and_exit(&self) {
        let pty = Pty::open();
        let socket = self.socket.to_string_lossy().into_owned();
        let mut cmd = ralph_command(&self.root, &["chat", "--connect", &socket]);
        pty.attach(&mut cmd);
        let mut client = Reaped(cmd.spawn().expect("spawn --connect client"));
        wait_until("client prompt", &self.root, || {
            pty.text().contains("main: ").then_some(())
        });
        pty.keys().write_all(&[4]).expect("send ctrl-d");
        wait_until("client exit after ctrl-d", &self.root, || {
            client.0.try_wait().expect("try_wait client")
        });
    }

    fn send_prompt(&self, harness: Harness, entry: &str, text: &str) {
        let files = harness.files(&self.store());
        fs::create_dir_all(&files.prompt).expect("prompt dir");
        fs::write(files.prompt.join(entry), text).expect("write prompt");
        wait_until(&format!("prompt {text} delivered"), &self.root, || {
            self.read(&harness.prompts_log())
                .contains(text)
                .then_some(())
        });
    }

    fn restart_graceful(&mut self) {
        let pid = self.serve.0.id().to_string();
        let status = Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .expect("send SIGTERM");
        assert!(status.success(), "SIGTERM failed");
        let exited = wait_until("serve graceful SIGTERM exit", &self.root, || {
            self.serve.0.try_wait().expect("try_wait serve")
        });
        assert!(
            exited.success(),
            "serve exited non-zero on SIGTERM: {exited}\n{}",
            dump(&self.root)
        );
        self.boot += 1;
        let (serve, socket) = Self::spawn_serve(&self.root, self.boot);
        self.serve = serve;
        self.socket = socket;
    }

    fn restart_after_crash(&mut self) {
        self.serve.0.kill().expect("SIGKILL serve");
        let _ = self.serve.0.wait();
        self.boot += 1;
        let (serve, socket) = Self::spawn_serve(&self.root, self.boot);
        self.serve = serve;
        self.socket = socket;
    }

    fn leftovers(&self) -> Vec<String> {
        let table = Command::new("/bin/ps")
            .args(["-axo", "pid=,command="])
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
            .unwrap_or_default();
        let root = self.root.to_string_lossy().into_owned();
        table
            .lines()
            .filter(|line| line.contains(&root))
            .filter_map(|line| line.split_whitespace().next().map(str::to_string))
            .collect()
    }
}

impl Drop for SurvivalFixture {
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

fn dump(root: &Path) -> String {
    let mut out = String::new();
    for name in [
        "serve-1.err",
        "serve-2.err",
        "claude-prompts.log",
        "codex-prompts.log",
        "agy-prompts.log",
        "cursor-prompts.log",
        "opencode-prompts.log",
        "opencode.pids",
        "opencode.port",
        "store/opencode-server.log",
        "store/opencode-session/w1",
    ] {
        if let Ok(text) = fs::read_to_string(root.join(name)) {
            out.push_str(&format!("--- {name}\n{text}\n"));
        }
    }
    out
}

fn wait_until<T>(what: &str, root: &Path, mut check: impl FnMut() -> Option<T>) -> T {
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

pub(crate) fn run_case(harness: Harness, mode: Mode) {
    let mut fixture = SurvivalFixture::start(harness);
    fixture.spawn_worker(harness);
    let initial_pids = fixture.pids(harness);
    assert!(
        !initial_pids.is_empty(),
        "no stub pid recorded for {}",
        harness.tag()
    );
    let first_pid = initial_pids[0];
    let files = harness.files(&fixture.store());
    match mode {
        Mode::ClientExit => {
            fixture.connect_and_exit();
            assert!(
                matches!(fixture.serve.0.try_wait(), Ok(None)),
                "serve exited when --connect client exited"
            );
            assert!(
                files.owner.exists(),
                "owner marker disappeared on client exit"
            );
            if harness.long_lived() {
                assert!(
                    pid_alive(first_pid),
                    "worker pid {first_pid} died on client exit"
                );
                assert_eq!(
                    fixture.pids(harness),
                    vec![first_pid],
                    "worker was unexpectedly respawned on client exit"
                );
            }
            fixture.send_prompt(harness, "0001", "AFTER-CLIENT-EXIT");
            if harness.long_lived() {
                assert_eq!(fixture.pids(harness), vec![first_pid]);
            }
        }
        Mode::Restart => {
            fixture.connect_and_exit();
            fixture.restart_graceful();
            if harness.long_lived() {
                wait_until(
                    "old worker pid stopped after SIGTERM",
                    &fixture.root,
                    || (!pid_alive(first_pid)).then_some(()),
                );
                wait_until("resumed worker pid started", &fixture.root, || {
                    fixture
                        .pids(harness)
                        .into_iter()
                        .find(|&pid| pid != first_pid && pid_alive(pid))
                });
            }
            wait_until("resumed owner marker present", &fixture.root, || {
                files.owner.exists().then_some(())
            });
            fixture.send_prompt(harness, "0002", "AFTER-RESTART");
            fixture.connect_and_exit();
        }
        Mode::Crash => {
            fixture.restart_after_crash();
            if harness.long_lived() {
                wait_until(
                    "orphaned worker pid swept after SIGKILL",
                    &fixture.root,
                    || (!pid_alive(first_pid)).then_some(()),
                );
                wait_until(
                    "resumed worker pid started after crash",
                    &fixture.root,
                    || {
                        fixture
                            .pids(harness)
                            .into_iter()
                            .find(|&pid| pid != first_pid && pid_alive(pid))
                    },
                );
            }
            wait_until("resumed owner marker after crash", &fixture.root, || {
                files.owner.exists().then_some(())
            });
            fixture.send_prompt(harness, "0003", "AFTER-CRASH");
            fixture.connect_and_exit();
        }
    }
}
