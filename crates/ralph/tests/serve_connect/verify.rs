use super::*;
use ralph_core::chat_socket::{check_socket_path, serve_socket_path, StoreKey};
use ralph_server::wire::store::default_runtime_root;
use std::io::{self, Error, ErrorKind};

// opencode has no one-shot pass, so this disables naps without running opencode.
const CONFIG: &str = "[chat]
harness = 'claude'
tag_entries = false
keepalive_hours = 0
[nap]
harness = 'opencode'
[workers]
verify_on_drift = false
";

fn sample() -> tempfile::TempDir {
    let dir = tempfile::tempdir_in("/tmp").expect("sample");
    let root = dir.path();
    Fixture::prepare(root, CONFIG);
    fs::write(
        root.join("calls.log"),
        "--verbose --input-format stream-json --output-format stream-json -p --include-partial-messages\n",
    )
    .expect("call");
    audit(root).expect("valid sample");
    dir
}

#[test]
fn rejects_changed_stub_bytes() {
    let dir = sample();
    fs::write(dir.path().join("bin/claude"), "#!/bin/sh\nexit 0\n").expect("replace stub");
    assert!(audit(dir.path()).is_err(), "accepted changed stub bytes");
}

#[test]
fn rejects_shadow_cli() {
    let dir = sample();
    fs::copy(dir.path().join("bin/claude"), dir.path().join("bin/codex")).expect("shadow");
    assert!(audit(dir.path()).is_err(), "accepted codex on child PATH");
}

#[test]
fn rejects_unexpected_call() {
    let dir = sample();
    writeln!(
        File::options()
            .append(true)
            .open(dir.path().join("calls.log"))
            .expect("calls"),
        "-p extra"
    )
    .expect("extra call");
    assert!(audit(dir.path()).is_err(), "accepted unexpected stub call");
}

#[test]
fn rejects_any_ledger_content() {
    let dir = sample();
    let ledger = dir.path().join("config/usage.jsonl");
    fs::write(&ledger, "").expect("empty");
    audit(dir.path()).expect("empty ledger");
    for data in ["{\"cost_usd\":0}\n", "{\"cost_usd\":1}\n", " ", "garbage"] {
        fs::write(&ledger, data).expect("ledger");
        assert!(
            audit(dir.path()).is_err(),
            "accepted ledger content {data:?}"
        );
    }
}

const HARNESSES: [&str; 8] = [
    "claude",
    "codex",
    "agy",
    "opencode",
    "agent",
    "cursor",
    "cursor-agent",
    "fx",
];

fn require_absent(path: &Path) -> io::Result<()> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(_) => Err(Error::other(format!("unexpected path {}", path.display()))),
    }
}

fn isolation(root: &Path) -> io::Result<String> {
    let bin = root.join("bin");
    let stub = bin.join("claude");
    let meta = stub.symlink_metadata()?;
    if !meta.is_file()
        || meta.permissions().mode() & 0o111 == 0
        || fs::read(&stub)? != STUB.as_bytes()
    {
        return Err(Error::other("bin/claude is not the executable STUB"));
    }
    let cmd = command(root, &[]);
    let path = cmd
        .get_envs()
        .find(|(k, _)| *k == "PATH")
        .and_then(|(_, v)| v)
        .ok_or_else(|| Error::other("missing child PATH"))?;
    let dirs = [bin.as_path(), Path::new("/usr/bin"), Path::new("/bin")];
    if !std::env::split_paths(path).eq(dirs) {
        return Err(Error::other("unexpected child PATH"));
    }
    for dir in dirs {
        for name in HARNESSES {
            let candidate = dir.join(name);
            if candidate != stub {
                require_absent(&candidate)?;
            }
        }
    }
    let config = root.join("config");
    if !config.symlink_metadata()?.is_dir() {
        return Err(Error::other("missing fixture config directory"));
    }
    let ledger = config.join("usage.jsonl");
    let state = match ledger.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => "absent",
        Err(e) => return Err(e),
        Ok(m) if m.is_file() && m.len() == 0 => "0 bytes",
        Ok(_) => return Err(Error::other("unexpected usage ledger content or type")),
    };
    Ok(format!(
        "stub={} executable, byte-identical to STUB\nPATH={path:?} checked={HARNESSES:?} only stub found\nledger={} {state}, 0 rows\n",
        stub.display(), ledger.display()
    ))
}

fn audit(root: &Path) -> io::Result<String> {
    let proof = isolation(root)?;
    let calls = fs::read_to_string(root.join("calls.log"))?;
    let mut chat = calls.lines().filter(|line| *line != "--version");
    let expected = chat.next().is_some_and(|line| {
        line.starts_with("--verbose ")
            && line.ends_with("--input-format stream-json --output-format stream-json -p --include-partial-messages")
    });
    if !expected || chat.next().is_some() {
        return Err(Error::other(format!("unexpected stub calls: {calls}")));
    }
    Ok(format!(
        "{proof}calls.log=1 stream-json chat, {} version probes\n",
        calls.lines().count() - 1
    ))
}

struct Capture<'a> {
    root: PathBuf,
    out: &'a Path,
    pty: &'a Pty,
}

impl Capture<'_> {
    fn save(&self) -> io::Result<()> {
        let bytes = self
            .pty
            .output
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        fs::write(self.out.join("screen.ansi"), &bytes)?;
        fs::write(
            self.out.join("screen.txt"),
            strip_escapes(&String::from_utf8_lossy(&bytes)),
        )?;
        for name in ["serve.err", "calls.log", "turns.log"] {
            fs::copy(self.root.join(name), self.out.join(name))?;
        }
        Ok(())
    }
}

impl Drop for Capture<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let _ = self.save();
        }
    }
}

fn check_turn(f: &Fixture) -> String {
    let proof = audit(f.root()).expect("cost gates");
    let turns = fs::read_to_string(f.root().join("turns.log")).expect("turns");
    assert_eq!(turns.lines().count(), 1, "{turns}");
    assert_eq!(turns.matches("HOLDTURN").count(), 1, "{turns}");
    proof
}

fn connected(links: &Links) -> bool {
    !links.open.lock().expect("links").is_empty()
}

#[test]
fn reconnect() {
    let out = tempfile::Builder::new()
        .prefix("verify-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("evidence")
        .keep();
    println!("evidence={}", out.display());
    let dir = tempfile::tempdir_in("/tmp").expect("short fixture");
    let root = dir.path();
    Fixture::prepare(root, CONFIG);
    let store = fs::canonicalize(root.join("store")).expect("store");
    let key = StoreKey::of(&store);
    let runtime = default_runtime_root().expect("runtime");
    let socket = serve_socket_path(&runtime, &key);
    check_socket_path(&runtime, &socket).expect("serve path");
    check_socket_path(root, &root.join("relay.sock")).expect("relay path");
    require_absent(socket.parent().expect("socket directory")).expect("new socket directory");
    let mut run = File::create(out.join("run.txt")).expect("run record");
    writeln!(
        run,
        "store={} key={} expected={}",
        store.display(),
        key.as_str(),
        socket.display()
    )
    .expect("store key");
    let cost = out.join("cost.txt");
    fs::write(&cost, isolation(root).expect("preflight")).expect("preflight record");
    let mut f = Fixture::start_prepared(dir, &[]);
    writeln!(
        run,
        "pid={} listening={}",
        f.serve.0.id(),
        f.socket.display()
    )
    .expect("owner");
    assert_eq!(f.socket, socket);
    let (mut chat, pty, links) = f.attach_by_relay();
    let capture = Capture {
        root: f.root().to_owned(),
        out: &out,
        pty: &pty,
    };
    isolation(f.root()).expect("before input");
    f.press(&pty, "HOLDTURN\r");
    f.turns_hold("HOLDTURN");
    check_turn(&f);
    assert!(connected(&links));
    assert!(!f.screen(&pty.output).contains(REPLY));
    let from = pty.output.lock().expect("output").len();
    f.cut(&pty, &links);
    f.wait_for("fresh sender reconnect", |f| {
        (connected(&links) && f.screen_from(&pty.output, from).contains("reconnected"))
            .then_some(())
    });
    writeln!(run, "cut_offset={from} reconnected=true live_link=true").expect("reconnect");
    check_turn(&f);
    assert!(!f.screen_from(&pty.output, from).contains(REPLY));
    f.release();
    f.wait_for("reply and prompt", |f| {
        let screen = f.screen_from(&pty.output, from);
        (screen.contains(REPLY) && pty.prompts()).then_some(())
    });
    assert_eq!(f.screen_from(&pty.output, from).matches(REPLY).count(), 1);
    check_turn(&f);
    assert!(chat.0.try_wait().expect("chat status").is_none());
    assert!(f.serve.0.try_wait().expect("serve status").is_none());
    chat.stop();
    f.serve.stop();
    f.wait_for("child shutdown", |f| f.leftovers().is_empty().then_some(()));
    capture.save().expect("save evidence");
    let screen = f.screen_from(&pty.output, from);
    assert_eq!(screen.matches(REPLY).count(), 1, "{screen}");
    let proof = check_turn(&f);
    writeln!(run, "reply={REPLY} count=1 HOLDTURN=1").expect("result");
    fs::write(cost, format!("{proof}PASS $0\n")).expect("cost proof");
}

#[test]
fn skill_runs_this_test() {
    let skill = include_str!("../../../../skills/verify/SKILL.md");
    assert!(skill.lines().any(|line| line == "cargo test -p ralph --test serve_connect -- --exact typing::verify::reconnect --nocapture"));
}
