use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const CLAUDE_STUB: &str = r#"#!/bin/sh
D="$(dirname "$0")/.."
case " $* " in *" --version "*) printf '%s\n' "2.1.314 (Claude Code)"; exit 0;; esac
sid=""
prev=""
worker=0
for arg in "$@"; do
  case "$prev" in
    --session-id|--resume) sid="$arg";;
  esac
  case "$arg" in
    --permission-prompt-tool) worker=1;;
  esac
  prev="$arg"
done
if [ "$worker" = "1" ]; then
  printf '%s\n' "$$" >> "$D/claude.pids"
fi
inited=0
while IFS= read -r line; do
  case "$line" in
    *'"type":"user"'*)
      if [ "$worker" = "1" ]; then
        printf '%s\n' "$line" >> "$D/claude-prompts.log"
      fi
      if [ "$inited" = "0" ]; then
        printf '{"type":"system","subtype":"init","session_id":"%s","mcp_servers":[{"name":"ralph-worker","status":"connected"}]}\n' "$sid"
        inited=1
      fi
      printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"r1","name":"mcp__ralph-worker__report","input":{"status":"done","text":"ok"}}]}}'
      printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}';;
  esac
done
"#;

const CODEX_STUB: &str = r#"#!/bin/sh
D="$(dirname "$0")/.."
printf '%s\n' "$$" >> "$D/codex.pids"
reply() { printf '{"id":%s,"result":%s}\n' "$id" "$1"; }
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      reply '{"userAgent":"ralph/0.164.0 (stub)"}';;
    *'"method":"account/read"'*)
      reply '{"account":{},"requiresOpenaiAuth":false}';;
    *'"method":"model/list"'*)
      reply '{"data":[]}';;
    *'"method":"thread/start"'*|*'"method":"thread/resume"'*)
      printf '%s\n' '{"method":"mcpServer/startupStatus/updated","params":{"name":"ralph-worker","status":"ready"}}'
      reply '{"thread":{"id":"codex-s1"}}';;
    *'"method":"turn/start"'*)
      printf '%s\n' "$line" >> "$D/codex-prompts.log"
      reply '{"turn":{"id":"t1"}}'
      printf '%s\n' '{"method":"item/completed","params":{"turnId":"t1","item":{"type":"mcpToolCall","server":"ralph-worker","tool":"report","status":"completed"}}}'
      printf '%s\n' '{"method":"turn/completed","params":{"threadId":"codex-s1","turn":{"id":"t1","status":"completed"}}}';;
  esac
done
"#;

const AGY_STUB: &str = r#"#!/bin/sh
D="$(dirname "$0")/.."
case " $* " in *" --version "*) printf '%s\n' "1.5.12"; exit 0;; esac
printf '%s\n' "$$" >> "$D/agy.pids"
reply() { printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$1"; }
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([^,}]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      reply '{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}';;
    *'"method":"session/new"'*|*'"method":"session/load"'*)
      reply '{"sessionId":"agy-s1","models":{"currentModelId":"stub-model","availableModels":[{"modelId":"stub-model","name":"Stub"}]},"configOptions":[{"id":"model","currentValue":"stub-model"}]}';;
    *'"method":"session/set_model"'*|*'"method":"session/close"'*)
      reply '{}';;
    *'"method":"session/prompt"'*)
      printf '%s\n' "$line" >> "$D/agy-prompts.log"
      mkdir -p "$D/store/reported"
      : > "$D/store/reported/w1"
      reply '{"stopReason":"end_turn"}';;
  esac
done
"#;

const CURSOR_STUB: &str = r#"#!/bin/sh
D="$(dirname "$0")/.."
case " $* " in *" --version "*) printf '%s\n' "2026.10.14"; exit 0;; esac
prompt=$(cat)
printf '%s\n' "$$" >> "$D/cursor.pids"
printf '%s | %s\n' "$*" "$prompt" >> "$D/cursor-prompts.log"
mkdir -p "$D/store/reported"
: > "$D/store/reported/w1"
printf '%s\n' '{"type":"system","subtype":"init","session_id":"cursor-s1"}'
printf '%s\n' '{"type":"result","subtype":"success","is_error":false}'
"#;

const OPENCODE_STUB: &str = r#"#!/bin/sh
D="$(dirname "$0")/.."
case " $* " in *" --version "*) printf '%s\n' "2.5.1"; exit 0;; esac
port=""
prev=""
for arg in "$@"; do
  if [ "$prev" = "--port" ]; then port="$arg"; fi
  prev="$arg"
done
printf '%s\n' "$$" >> "$D/opencode.pids"
printf '%s %s %s\n' "$port" "$OPENCODE_PASSWORD" "$$" > "$D/opencode.port.tmp"
mv "$D/opencode.port.tmp" "$D/opencode.port"
child=""
cleanup() {
  if [ -n "$child" ]; then kill "$child" 2>/dev/null; fi
  exit 0
}
trap cleanup TERM INT
while :; do
  sleep 300 &
  child=$!
  wait "$child"
done
"#;

pub(crate) fn install_all(root: &Path) {
    let bin = root.join("bin");
    fs::create_dir_all(&bin).expect("bin dir");
    for (name, body) in [
        ("claude", CLAUDE_STUB),
        ("codex", CODEX_STUB),
        ("agy", AGY_STUB),
        ("agent", CURSOR_STUB),
        ("opencode", OPENCODE_STUB),
    ] {
        let path = bin.join(name);
        fs::write(&path, body).expect("write stub");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod stub");
    }
}

pub(crate) fn pid_alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

struct OpencodeState {
    root: PathBuf,
    stop: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
    sessions: Arc<Mutex<HashSet<String>>>,
}

pub(crate) struct OpencodeStub {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl OpencodeStub {
    pub(crate) fn start(root: PathBuf) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(OpencodeState {
            root,
            stop: Arc::clone(&stop),
            generation: Arc::new(AtomicU64::new(0)),
            sessions: Arc::new(Mutex::new(HashSet::new())),
        });
        let handle = thread::spawn(move || watch_port_file(state));
        Self {
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for OpencodeStub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn parse_port_file(text: &str) -> Option<(u16, u32)> {
    let mut parts = text.split_whitespace();
    let port: u16 = parts.next()?.parse().ok()?;
    let _password = parts.next()?;
    let pid: u32 = parts.next()?.parse().ok()?;
    Some((port, pid))
}

fn watch_port_file(state: Arc<OpencodeState>) {
    let port_file = state.root.join("opencode.port");
    let mut active: Option<(u16, u32)> = None;
    while !state.stop.load(Ordering::SeqCst) {
        if let Ok(text) = fs::read_to_string(&port_file) {
            if let Some(target) = parse_port_file(&text) {
                if active != Some(target) && pid_alive(target.1) {
                    active = Some(target);
                    let my_gen = state.generation.fetch_add(1, Ordering::SeqCst) + 1;
                    let shared = Arc::clone(&state);
                    thread::spawn(move || serve_port(shared, target.0, target.1, my_gen));
                }
            }
        }
        thread::sleep(Duration::from_millis(15));
    }
}

fn bind_with_retry(port: u16, stop: &AtomicBool) -> Option<TcpListener> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !stop.load(Ordering::SeqCst) && Instant::now() < deadline {
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)) {
            let _ = listener.set_nonblocking(true);
            return Some(listener);
        }
        thread::sleep(Duration::from_millis(20));
    }
    None
}

fn serve_port(state: Arc<OpencodeState>, port: u16, pid: u32, my_gen: u64) {
    let Some(listener) = bind_with_retry(port, &state.stop) else {
        return;
    };
    while !state.stop.load(Ordering::SeqCst)
        && state.generation.load(Ordering::SeqCst) == my_gen
        && pid_alive(pid)
    {
        match listener.accept() {
            Ok((stream, _)) => {
                let shared = Arc::clone(&state);
                thread::spawn(move || handle_http(stream, shared, pid, my_gen));
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => break,
        }
    }
}

fn read_http_request(stream: &TcpStream) -> Option<(String, String, String)> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).ok()? == 0 {
        return None;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let mut content_len: usize = 0;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).ok()? == 0 {
            break;
        }
        let trimmed = header.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0);
            }
        }
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader.read_exact(&mut body).ok()?;
    }
    let body = String::from_utf8_lossy(&body).into_owned();
    Some((method, path, body))
}

fn write_json(stream: &mut TcpStream, status: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

fn stream_sse(stream: &mut TcpStream, state: &OpencodeState, pid: u32, my_gen: u64) {
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n: connected\n\n";
    if stream.write_all(head.as_bytes()).is_err() || stream.flush().is_err() {
        return;
    }
    while !state.stop.load(Ordering::SeqCst)
        && state.generation.load(Ordering::SeqCst) == my_gen
        && pid_alive(pid)
    {
        thread::sleep(Duration::from_millis(100));
        if stream.write_all(b": keepalive\n\n").is_err() || stream.flush().is_err() {
            break;
        }
    }
}

fn handle_http(mut stream: TcpStream, state: Arc<OpencodeState>, pid: u32, my_gen: u64) {
    if let Err(err) = stream.set_nonblocking(false) {
        eprintln!("opencode stub: could not make the stream blocking: {err}");
        return;
    }
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let Some((method, raw_path, body)) = read_http_request(&stream) else {
        return;
    };
    let path = raw_path.split('?').next().unwrap_or(&raw_path);
    match (method.as_str(), path) {
        ("GET", "/api/info") => write_json(&mut stream, "200 OK", r#"{"ok":true}"#),
        ("GET", "/api/session/active") => write_json(&mut stream, "200 OK", r#"{"data":{}}"#),
        ("GET", "/api/event") => stream_sse(&mut stream, &state, pid, my_gen),
        ("POST", "/api/session") => {
            if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&body) {
                if let Some(id) = parsed["id"].as_str() {
                    if let Ok(mut sessions) = state.sessions.lock() {
                        sessions.insert(id.to_string());
                    }
                }
                let reply = serde_json::json!({ "data": parsed }).to_string();
                write_json(&mut stream, "200 OK", &reply);
            } else {
                write_json(&mut stream, "400 Bad Request", r#"{"error":"bad json"}"#);
            }
        }
        ("GET", path)
            if path.starts_with("/api/session/")
                && (path.ends_with("/permission") || path.ends_with("/message")) =>
        {
            write_json(&mut stream, "200 OK", r#"{"data":[]}"#);
        }
        ("GET", path) if path.starts_with("/api/session/") => {
            let id = path.trim_start_matches("/api/session/");
            let exists = state
                .sessions
                .lock()
                .map(|sessions| sessions.contains(id))
                .unwrap_or(false);
            if exists {
                let reply = serde_json::json!({ "data": { "id": id } }).to_string();
                write_json(&mut stream, "200 OK", &reply);
            } else {
                write_json(&mut stream, "404 Not Found", r#"{"error":"not found"}"#);
            }
        }
        ("POST", path) if path.starts_with("/api/session/") && path.ends_with("/prompt") => {
            let log = state.root.join("opencode-prompts.log");
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log) {
                let _ = writeln!(file, "{body}");
            }
            let reported = state.root.join("store/reported");
            let _ = fs::create_dir_all(&reported);
            let _ = fs::write(reported.join("w1"), "");
            write_json(&mut stream, "200 OK", r#"{"ok":true}"#);
        }
        _ => write_json(&mut stream, "404 Not Found", "{}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{self, Receiver, Sender};
    use ureq::unversioned::{
        resolver::DefaultResolver,
        transport::{ConnectionDetails, Connector, TcpConnector, Transport},
    };

    #[derive(Debug)]
    struct DelayPrompt {
        connected: Sender<()>,
        handling: Mutex<Receiver<()>>,
    }

    impl<T: Transport> Connector<T> for DelayPrompt {
        type Out = T;

        fn connect(
            &self,
            _: &ConnectionDetails,
            connection: Option<T>,
        ) -> Result<Option<T>, ureq::Error> {
            self.connected.send(()).expect("notify TCP connection");
            let handling = self.handling.lock().expect("lock handler notification");
            handling
                .recv_timeout(Duration::from_secs(2))
                .expect("stub accepted the connection");
            let _ = handling.recv_timeout(Duration::from_millis(100));
            Ok(connection)
        }
    }

    #[test]
    fn opencode_stub_replies_to_a_delayed_prompt() {
        let root = tempfile::tempdir().expect("stub root");
        let state = Arc::new(OpencodeState {
            root: root.path().to_owned(),
            stop: Arc::default(),
            generation: Arc::default(),
            sessions: Arc::default(),
        });
        let listener = bind_with_retry(0, &state.stop).expect("bind stub");
        let address = listener.local_addr().expect("stub address");
        let (connected_tx, connected_rx) = mpsc::channel();
        let (handling_tx, handling_rx) = mpsc::channel();
        let client = thread::spawn(move || {
            let config = ureq::Agent::config_builder()
                .proxy(None)
                .timeout_global(Some(Duration::from_secs(2)))
                .build();
            let agent = ureq::Agent::with_parts(
                config,
                TcpConnector::default().chain(DelayPrompt {
                    connected: connected_tx,
                    handling: Mutex::new(handling_rx),
                }),
                DefaultResolver::default(),
            );
            agent
                .post(format!("http://{address}/api/session/test/prompt"))
                .send_empty()
                .map(|reply| reply.status().as_u16())
                .map_err(|error| error.to_string())
        });
        connected_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("client connected");
        let deadline = Instant::now() + Duration::from_secs(2);
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(err)
                    if err.kind() == std::io::ErrorKind::WouldBlock
                        && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(err) => panic!("accept prompt connection: {err}"),
            }
        };
        stream.set_nonblocking(true).expect("nonblocking stream");
        handling_tx.send(()).expect("notify accepted connection");
        handle_http(stream, state, std::process::id(), 0);
        drop(handling_tx);
        assert_eq!(client.join().expect("prompt client"), Ok(200));
    }
}
