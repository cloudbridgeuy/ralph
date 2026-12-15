use super::*;
use crate::permission_queue::host_process_token;
use ralph_core::worker::{BlockedContent, PermissionAnswer, WorkerCommand};

fn record(session_id: &str, inbox: &str) -> String {
    OpencodeRecord {
        session_id: SessionId::new(session_id),
        cwd: PathBuf::from("/w"),
        model: "github-copilot/claude-haiku-4.5".to_string(),
        inbox: PathBuf::from(inbox),
        scheduled: false,
    }
    .render()
}

#[test]
fn a_claim_left_by_a_dead_chat_is_cleared_when_the_host_is_built() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join(OPENCODE_SESSION_DIR);
    fs::create_dir_all(&session).unwrap();
    fs::write(session.join("A"), record("ses_a", "/i")).unwrap();
    let files = HandoffFiles::opencode(dir.path(), "A");
    fs::write(&files.claim, "{}").unwrap();
    let other = HandoffFiles::opencode(dir.path(), "B");
    fs::write(&other.claim, "{}").unwrap();
    OpencodeHost::new(dir.path().to_path_buf());
    assert!(!files.claim.exists());
    assert!(other.claim.exists());
    assert!(session.join("A").exists());
}

#[test]
fn load_sessions_keys_by_session_id_and_skips_bad_and_scheduled_records() {
    let store = tempfile::tempdir().unwrap();
    let dir = store.path().join(OPENCODE_SESSION_DIR);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("GUZ-1"), record("ses_one", "/inbox")).unwrap();
    fs::write(dir.join("GUZ-2"), "garbage").unwrap();
    let scheduled = record("ses_sched", "/inbox").replacen('{', r#"{"scheduled":true,"#, 1);
    fs::write(dir.join("sched-a"), scheduled).unwrap();
    fs::write(dir.join(".tmp"), record("ses_tmp", "/inbox")).unwrap();
    let sessions = load_sessions(store.path(), true);
    assert_eq!(sessions.len(), 1);
    let session = &sessions[&SessionId::new("ses_one")];
    assert_eq!(session.target.worker.as_str(), "GUZ-1");
    assert_eq!(session.target.inbox, PathBuf::from("/inbox"));
    assert_eq!(
        session.target.markers,
        WorkerMarkers::new(store.path(), "GUZ-1")
    );
    assert_eq!(
        session.target.site,
        Some(WorkerSite {
            store: store.path().to_path_buf(),
            id: "GUZ-1".to_string(),
            worktree: PathBuf::from("/w"),
        })
    );
    assert_eq!(session.turn, TurnState::default());
    let off = load_sessions(store.path(), false);
    assert_eq!(off[&SessionId::new("ses_one")].target.site, None);
}

#[test]
fn a_store_file_that_is_not_a_worker_id_is_skipped() {
    let store = tempfile::tempdir().unwrap();
    let dir = store.path().join(OPENCODE_SESSION_DIR);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("GUZ-1"), record("ses_one", "/inbox")).unwrap();
    fs::write(dir.join("bad_id"), record("ses_bad", "/inbox")).unwrap();
    let loaded: Vec<SessionId> = load_sessions(store.path(), true).into_keys().collect();
    assert_eq!(loaded, [SessionId::new("ses_one")]);
}

#[test]
fn load_sessions_is_empty_without_records() {
    let store = tempfile::tempdir().unwrap();
    assert!(load_sessions(store.path(), true).is_empty());
}

#[test]
fn free_port_returns_an_assigned_port() {
    assert!(free_port().unwrap() > 0);
}

#[test]
fn random_password_is_32_hex_chars_and_fresh() {
    let first = random_password().unwrap();
    assert_eq!(first.len(), 32);
    assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(first, random_password().unwrap());
}

#[test]
fn read_lines_forwards_every_line_then_ends() {
    let (sender, feed) = mpsc::channel();
    read_lines("data: a\n\n: heartbeat\n".as_bytes(), &sender);
    let lines: Vec<Option<String>> = feed
        .try_iter()
        .map(|item| match item {
            Feed::Line(line) => Some(line),
            Feed::Ended => None,
        })
        .collect();
    assert_eq!(
        lines,
        vec![
            Some("data: a".to_string()),
            Some(String::new()),
            Some(": heartbeat".to_string()),
            None
        ]
    );
}

#[test]
fn survivors_keep_only_live_pids() {
    let own = std::process::id();
    assert_eq!(survivors(&[own, u32::MAX - 1]), vec![own]);
}

fn assert_random_host_token(token: &str) {
    let prefix = format!("{}-", std::process::id());
    let suffix = token
        .strip_prefix(&prefix)
        .unwrap_or_else(|| panic!("expected token starting with {prefix:?}, got {token:?}"));
    assert_eq!(
        suffix.len(),
        16,
        "expected 16-char lowercase hex suffix, got {suffix:?} in {token:?}"
    );
    assert!(
        suffix
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')),
        "expected lowercase hex suffix, got {suffix:?}"
    );
}

#[test]
fn host_process_token_uses_random_entropy_and_opencode_prefixes_permission_ids() {
    let first = host_process_token();
    let second = host_process_token();
    assert_random_host_token(&first);
    assert_random_host_token(&second);
    assert_ne!(
        first, second,
        "back-to-back tokens must use random entropy, not wall-clock ms"
    );

    let dir = tempfile::tempdir().unwrap();
    let sessions = dir.path().join(OPENCODE_SESSION_DIR);
    fs::create_dir_all(&sessions).unwrap();
    let session_id = SessionId::new("ses_perm");
    let worker_id = WorkerId::parse("W1").unwrap();
    fs::write(sessions.join("W1"), record("ses_perm", "/inbox")).unwrap();

    let host = OpencodeHost::new(dir.path().to_path_buf());
    host.apply(
        &session_id,
        SessionUpdate::Blocked(PermissionAsked {
            id: "per_1".to_string(),
            session_id: session_id.clone(),
            action: "shell".to_string(),
            resources: vec!["ls".to_string()],
            save: Vec::new(),
        }),
    );

    let markers = WorkerMarkers::new(dir.path(), "W1");
    let raw = fs::read_to_string(&markers.blocked).unwrap();
    let content: BlockedContent = serde_json::from_str(&raw).unwrap();
    let prefix = content
        .request_id
        .strip_suffix(".per_1")
        .unwrap_or_else(|| {
            panic!(
                "expected OpenCode request_id prefixed with host process token, got {:?}",
                content.request_id
            )
        });
    assert_random_host_token(prefix);
    assert_eq!(content.pending, vec![content.request_id.clone()]);

    let mut worker = host.worker(&worker_id, &session_id);
    let raw_err = worker
        .send(WorkerCommand::AnswerPermission(PermissionAnswer {
            request_id: "per_1".to_string(),
            option_id: "once".to_string(),
        }))
        .unwrap_err();
    assert!(
        raw_err.starts_with("stale request"),
        "raw unprefixed request_id must be rejected as stale, got: {raw_err}"
    );
    let prefixed_err = worker
        .send(WorkerCommand::AnswerPermission(PermissionAnswer {
            request_id: content.request_id,
            option_id: "once".to_string(),
        }))
        .unwrap_err();
    assert!(
        prefixed_err.contains("opencode server is not running"),
        "prefixed request_id should pass validation and reach the server call, got: {prefixed_err}"
    );
}
