use super::SessionId;
use crate::worker::{Report, WorkerId, OPENCODE_SCHEDULE_REFUSAL};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const RECONNECT_LIMIT: u32 = 5;
pub const RECONNECT_DELAY: Duration = Duration::from_secs(2);
pub const SILENCE_TIMEOUT: Duration = Duration::from_secs(45);
pub const OPENCODE_SESSION_DIR: &str = "opencode-session";
pub const OPENCODE_SERVER_LOG: &str = "opencode-server.log";
pub const OPENCODE_PASSWORD_ENV: &str = "OPENCODE_PASSWORD";
const LOG_TAIL_LINES: usize = 20;
const SERVER_HOST: &str = "127.0.0.1";
const SERVER_USER: &str = "opencode";
const BASE64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn reconnect_delay(attempt: u32) -> Option<Duration> {
    (attempt < RECONNECT_LIMIT).then_some(RECONNECT_DELAY)
}

pub fn opencode_session_path(store: &Path, id: &str) -> PathBuf {
    store.join(OPENCODE_SESSION_DIR).join(id)
}

pub fn opencode_server_log(store: &Path) -> PathBuf {
    store.join(OPENCODE_SERVER_LOG)
}

pub fn server_url(port: u16) -> String {
    format!("http://{SERVER_HOST}:{port}")
}

pub fn opencode_serve_command(port: u16) -> Vec<String> {
    [
        "opencode",
        "serve",
        "--hostname",
        SERVER_HOST,
        "--port",
        &port.to_string(),
    ]
    .map(str::to_string)
    .to_vec()
}

pub fn spawn_failure(program: &str, error: &std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::NotFound {
        format!("{program} not found on PATH (ralph starts it directly with its own environment)")
    } else {
        format!("could not start the {program} server: {error}")
    }
}

pub fn start_failure(problem: &str, log: &str) -> String {
    let lines: Vec<&str> = log.lines().collect();
    let tail = &lines[lines.len().saturating_sub(LOG_TAIL_LINES)..];
    if tail.iter().all(|line| line.trim().is_empty()) {
        format!("{problem} (the server log is empty)")
    } else {
        format!("{problem}; last server log lines:\n{}", tail.join("\n"))
    }
}

fn base64(bytes: &[u8]) -> String {
    bytes
        .chunks(3)
        .flat_map(|chunk| {
            let word = chunk.iter().enumerate().fold(0u32, |word, (at, byte)| {
                word | u32::from(*byte) << (16 - 8 * at)
            });
            (0..4).map(move |at| {
                if at <= chunk.len() {
                    char::from(BASE64_ALPHABET[((word >> (18 - 6 * at)) & 63) as usize])
                } else {
                    '='
                }
            })
        })
        .collect()
}

pub fn basic_auth(password: &str) -> String {
    format!(
        "Basic {}",
        base64(format!("{SERVER_USER}:{password}").as_bytes())
    )
}

pub fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub const RECORD_UNREADABLE: &str = "its record is unreadable";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpencodeRecord {
    pub session_id: SessionId,
    pub cwd: PathBuf,
    pub model: String,
    pub inbox: PathBuf,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scheduled: bool,
}

impl OpencodeRecord {
    pub fn parse(text: &str) -> Option<Self> {
        serde_json::from_str(text).ok()
    }

    pub fn resumable(text: &str) -> Result<Self, &'static str> {
        match Self::parse(text) {
            Some(record) if record.scheduled => Err(OPENCODE_SCHEDULE_REFUSAL),
            record => record.ok_or(RECORD_UNREADABLE),
        }
    }

    pub fn render(&self) -> String {
        json!(self).to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordRead<'a> {
    Missing,
    Failed,
    Text(&'a str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerStep {
    Drop,
    Keep,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadableRecord(pub WorkerId);

impl fmt::Display for UnreadableRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let id = &self.0;
        write!(
            f,
            "worker {id} has an unreadable opencode record; close {id} first"
        )
    }
}

impl std::error::Error for UnreadableRecord {}

pub fn owner_step(
    worker: &WorkerId,
    record: RecordRead<'_>,
) -> Result<OwnerStep, UnreadableRecord> {
    match record {
        RecordRead::Missing => Ok(OwnerStep::Drop),
        RecordRead::Text(text) if OpencodeRecord::parse(text).is_some() => Ok(OwnerStep::Keep),
        RecordRead::Failed | RecordRead::Text(_) => Err(UnreadableRecord(worker.clone())),
    }
}

pub fn opencode_failure_report(id: &WorkerId, at: DateTime<Utc>, problem: &str) -> Report {
    Report::ralph_blocked(id, at, format!("The opencode turn failed: {problem}."))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerLink {
    Up,
    Starting,
    GaveUp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionRemoval {
    Delete,
    ForgetLocal,
}

pub fn server_link(alive: bool, supervisor: ServerLink) -> ServerLink {
    match (alive, supervisor) {
        (true, _) => ServerLink::Up,
        (false, ServerLink::GaveUp) => ServerLink::GaveUp,
        (false, _) => ServerLink::Starting,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupervisorStep {
    Idle,
    Start,
    Watch,
}

pub fn supervisor_step(has_sessions: bool, server_present: bool) -> SupervisorStep {
    match (server_present, has_sessions) {
        (true, _) => SupervisorStep::Watch,
        (false, true) => SupervisorStep::Start,
        (false, false) => SupervisorStep::Idle,
    }
}

pub fn close_starts_server(removal: SessionRemoval, server_present: bool) -> bool {
    removal == SessionRemoval::Delete && !server_present
}

pub fn session_removal(link: ServerLink) -> SessionRemoval {
    match link {
        ServerLink::GaveUp => SessionRemoval::ForgetLocal,
        ServerLink::Up | ServerLink::Starting => SessionRemoval::Delete,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::SERVER_STOPPED;

    #[test]
    fn an_unreadable_record_refuses_the_id() {
        let worker = WorkerId::parse("A").unwrap();
        let valid = OpencodeRecord {
            session_id: SessionId::new("ses_a"),
            cwd: PathBuf::from("/w"),
            model: "m".into(),
            inbox: PathBuf::from("/i"),
            scheduled: false,
        }
        .render();
        for record in [RecordRead::Text(""), RecordRead::Failed] {
            assert_eq!(
                owner_step(&worker, record),
                Err(UnreadableRecord(worker.clone()))
            );
        }
        assert_eq!(
            owner_step(&worker, RecordRead::Missing),
            Ok(OwnerStep::Drop)
        );
        assert_eq!(
            owner_step(&worker, RecordRead::Text(&valid)),
            Ok(OwnerStep::Keep)
        );
    }

    #[test]
    fn reconnect_delay_allows_five_attempts_two_seconds_apart() {
        for attempt in 0..RECONNECT_LIMIT {
            assert_eq!(reconnect_delay(attempt), Some(Duration::from_secs(2)));
        }
        assert_eq!(reconnect_delay(RECONNECT_LIMIT), None);
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(
            base64(b"Aladdin:open sesame"),
            "QWxhZGRpbjpvcGVuIHNlc2FtZQ=="
        );
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"foo"), "Zm9v");
    }

    #[test]
    fn basic_auth_uses_the_opencode_user() {
        assert_eq!(basic_auth("s3cret"), "Basic b3BlbmNvZGU6czNjcmV0");
    }

    #[test]
    fn hex_encode_pads_each_byte() {
        assert_eq!(hex_encode(&[0, 15, 16, 255]), "000f10ff");
        assert_eq!(hex_encode(&[]), "");
    }

    #[test]
    fn serve_command_runs_opencode_directly() {
        assert_eq!(
            opencode_serve_command(4096),
            [
                "opencode",
                "serve",
                "--hostname",
                "127.0.0.1",
                "--port",
                "4096"
            ]
        );
        assert_eq!(server_url(4096), "http://127.0.0.1:4096");
    }

    #[test]
    fn start_failure_appends_the_last_twenty_log_lines() {
        let log: String = (1..=30).map(|n| format!("line {n}\n")).collect();
        let message = start_failure("not healthy", &log);
        assert!(message.starts_with("not healthy; last server log lines:\nline 11\n"));
        assert!(message.ends_with("line 30"));
        assert!(!message.contains("line 10\n"));
    }

    #[test]
    fn spawn_failure_names_a_missing_binary() {
        let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert!(spawn_failure("opencode", &missing).starts_with("opencode not found on PATH"));
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(spawn_failure("opencode", &denied).starts_with("could not start the opencode"));
    }

    #[test]
    fn start_failure_says_when_the_log_is_empty() {
        assert_eq!(
            start_failure("exited at start: exit status: 1", " \n"),
            "exited at start: exit status: 1 (the server log is empty)"
        );
    }

    #[test]
    fn paths_live_under_the_store() {
        let store = Path::new("/s");
        assert_eq!(
            opencode_session_path(store, "GUZ-1"),
            Path::new("/s/opencode-session/GUZ-1")
        );
        assert_eq!(
            opencode_server_log(store),
            Path::new("/s/opencode-server.log")
        );
    }

    #[test]
    fn record_round_trips_and_rejects_garbage() {
        let record = OpencodeRecord {
            session_id: SessionId::new("ses_one"),
            cwd: PathBuf::from("/w"),
            model: "github-copilot/claude-haiku-4.5".to_string(),
            inbox: PathBuf::from("/i"),
            scheduled: false,
        };
        assert!(!record.render().contains("scheduled"));
        assert_eq!(OpencodeRecord::parse(&record.render()), Some(record));
        assert_eq!(OpencodeRecord::parse("not json"), None);
    }

    #[test]
    fn an_old_session_record_reads_and_renders_the_same_json() {
        let old = r#"{"cwd":"/w","inbox":"/i","model":"p/m","session_id":"ses_ralphGUZ-1"}"#;
        let rendered = OpencodeRecord::parse(old).unwrap().render();
        let json = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        assert_eq!(json(&rendered), json(old));
    }

    #[test]
    fn a_scheduled_record_is_not_resumed_and_says_why() {
        let record = |scheduled| OpencodeRecord {
            session_id: SessionId::new("ses_one"),
            cwd: PathBuf::from("/w"),
            model: "m".to_string(),
            inbox: PathBuf::from("/i"),
            scheduled,
        };
        let attended = record(false);
        assert_eq!(OpencodeRecord::resumable(&attended.render()), Ok(attended));
        assert_eq!(
            OpencodeRecord::resumable("not json"),
            Err(RECORD_UNREADABLE)
        );
        let refusal = OpencodeRecord::resumable(&record(true).render())
            .err()
            .unwrap_or_default();
        assert!(
            refusal.contains("scheduled opencode workers are not supported yet"),
            "{refusal:?}"
        );
    }

    #[test]
    fn record_keeps_the_scheduled_flag() {
        let record = OpencodeRecord {
            session_id: SessionId::new("ses_one"),
            cwd: PathBuf::from("/w"),
            model: "github-copilot/claude-haiku-4.5".to_string(),
            inbox: PathBuf::from("/i"),
            scheduled: true,
        };
        assert_eq!(OpencodeRecord::parse(&record.render()), Some(record));
    }

    #[test]
    fn failure_report_blocks_with_the_problem() {
        let report = opencode_failure_report(
            &WorkerId::parse("GUZ-1").unwrap(),
            chrono::DateTime::UNIX_EPOCH,
            SERVER_STOPPED,
        );
        assert_eq!(report.from.to_string(), "GUZ-1");
        assert_eq!(report.status.as_str(), "blocked");
        assert_eq!(
            report.text,
            "The opencode turn failed: the opencode server stopped during the turn."
        );
    }

    #[test]
    fn a_gave_up_server_forgets_the_session_locally() {
        let dead = server_link(false, ServerLink::GaveUp);
        assert_eq!(session_removal(dead), SessionRemoval::ForgetLocal);
        let started_later = server_link(true, ServerLink::GaveUp);
        assert_eq!(session_removal(started_later), SessionRemoval::Delete);
    }

    #[test]
    fn a_starting_server_still_deletes() {
        let link = server_link(false, ServerLink::Starting);
        assert_eq!(session_removal(link), SessionRemoval::Delete);
    }

    #[test]
    fn the_supervisor_starts_no_server_without_sessions() {
        assert_eq!(supervisor_step(false, false), SupervisorStep::Idle);
        assert_eq!(supervisor_step(true, false), SupervisorStep::Start);
        assert_eq!(supervisor_step(false, true), SupervisorStep::Watch);
        assert_eq!(supervisor_step(true, true), SupervisorStep::Watch);
    }

    #[test]
    fn closing_a_recorded_worker_starts_a_server_first() {
        assert!(close_starts_server(SessionRemoval::Delete, false));
        assert!(!close_starts_server(SessionRemoval::Delete, true));
        assert!(!close_starts_server(SessionRemoval::ForgetLocal, false));
    }
}
