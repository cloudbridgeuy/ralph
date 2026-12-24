use super::*;
use ralph_core::worker::WorkerId;
use std::path::Path;

fn git(repo: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn snapshots() -> (tempfile::TempDir, WorkerId) {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let store = dir.path().join("store");
    std::fs::create_dir(&repo).unwrap();
    let record = ralph_core::worker::spawn_record_path(&store, "A");
    std::fs::create_dir_all(record.parent().unwrap()).unwrap();
    std::fs::write(&record, r#"{"ticket":"GUZ-1","tracker":"linear","at":1}"#).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("file.txt"), "base\n").unwrap();
    git(&repo, &["add", "file.txt"]);
    git(
        &repo,
        &[
            "-c",
            "user.name=Tour Test",
            "-c",
            "user.email=tour@example.invalid",
            "commit",
            "-qm",
            "base",
        ],
    );
    let snapshots =
        ralph_server::snapshot::Snapshotter::open(&store, &repo, ralph_core::snapshot::CHAT_OWNER)
            .unwrap();
    snapshots.snapshot("refs/ralph/workers/A/turn-0").unwrap();
    std::fs::write(repo.join("file.txt"), "snapshot content\n").unwrap();
    snapshots.snapshot("refs/ralph/workers/A/turn-1").unwrap();
    std::fs::write(repo.join("file.txt"), "later edit\n").unwrap();
    (dir, WorkerId::parse("A").unwrap())
}

fn pinned(dir: &Path, worker: &WorkerId) -> source::Pinned {
    source::capture(&dir.join("store"), &dir.join("repo"), worker).unwrap()
}

#[test]
fn dirty_snapshot_wins_over_head() {
    let (dir, worker) = snapshots();
    let result = pinned(dir.path(), &worker);
    let file = result
        .evidence
        .files
        .iter()
        .find(|file| file.path == "file.txt")
        .unwrap();
    assert_eq!(file.before.as_deref(), Some("base\n"));
    assert_eq!(file.after.as_deref(), Some("snapshot content\n"));
    assert!(result.evidence.after.contains("uncommitted"));
}

#[test]
fn prompt_requires_descriptive_names_and_literal_quotes() {
    let (dir, worker) = snapshots();
    let evidence = pinned(dir.path(), &worker);
    let brief = source::brief(&dir.path().join("plans"), "GUZ-1").unwrap();
    let prompt = source::prompt("Title", "Ticket body", &evidence, &brief).unwrap();
    assert!(prompt
        .contains("Give example threads, workers, files and other objects descriptive names."));
    assert!(prompt.contains("Never use bare letters like “a” and “b” as names in the story."));
    assert!(prompt.contains("Copy every code quote byte-for-byte from Git"));
    assert!(prompt.contains("snapshot content"));
}

#[test]
fn missing_plan_informs_writer_and_viewer() {
    let dir = tempfile::tempdir().unwrap();
    let brief = source::brief(dir.path(), "GUZ-1").unwrap();
    assert_eq!(brief.writer_notice(), "The approved brief is missing.");
    assert!(matches!(
        brief.viewer_notice(),
        ralph_core::tour::BriefNotice::Missing
    ));
}

#[test]
fn unsafe_plan_is_never_opened() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("plans");
    let ticket = root.join("GUZ-1");
    std::fs::create_dir_all(&ticket).unwrap();
    let secret = dir.path().join("secret");
    std::fs::write(&secret, "private secret marker").unwrap();
    std::os::unix::fs::symlink(&secret, ticket.join("plan.md")).unwrap();
    let brief = source::brief(&root, "GUZ-1").unwrap();
    assert!(matches!(
        brief.viewer_notice(),
        ralph_core::tour::BriefNotice::Unsafe
    ));
    assert!(!brief.writer_notice().contains("private secret marker"));
}

#[test]
fn brief_loss_before_and_after_spend_is_disclosed() {
    let dir = tempfile::tempdir().unwrap();
    let ticket = dir.path().join("GUZ-1");
    std::fs::create_dir(&ticket).unwrap();
    let plan = ticket.join("plan.md");
    std::fs::write(&plan, "approved brief").unwrap();
    let mut before = source::brief(dir.path(), "GUZ-1").unwrap();
    std::fs::remove_file(&plan).unwrap();
    before.recheck_before().unwrap();
    assert_eq!(before.writer_notice(), "The approved brief is missing.");
    std::fs::write(&plan, "approved brief").unwrap();
    let mut after = source::brief(dir.path(), "GUZ-1").unwrap();
    std::fs::remove_file(&plan).unwrap();
    after.recheck_after().unwrap();
    assert!(matches!(
        after.viewer_notice(),
        ralph_core::tour::BriefNotice::UsedBeforeLoss
    ));
}

#[test]
fn missing_ticket_or_nvim_costs_nothing() {
    let (dir, worker) = snapshots();
    let evidence = pinned(dir.path(), &worker);
    for (ticket, nvim) in [(None, Ok("0.12.5")), (Some("GUZ-1"), Err("not found"))] {
        let calls = std::cell::Cell::new(0);
        let result = run_with(
            &evidence.evidence,
            ticket,
            || nvim.map(str::to_owned).map_err(str::to_owned),
            |_| {
                calls.set(calls.get() + 1);
                Ok("{}".to_owned())
            },
            |_| Ok(()),
        );
        assert!(result.is_err());
        assert_eq!(calls.get(), 0);
    }
}

#[test]
fn old_or_unreadable_nvim_stays_in_chat() {
    let (dir, worker) = snapshots();
    let evidence = pinned(dir.path(), &worker);
    for nvim in [Ok("0.11.0"), Err("permission denied")] {
        let calls = std::cell::Cell::new(0);
        let result = run_with(
            &evidence.evidence,
            Some("GUZ-1"),
            || nvim.map(str::to_owned).map_err(str::to_owned),
            |_| {
                calls.set(calls.get() + 1);
                Ok("{}".to_owned())
            },
            |_| Ok(()),
        );
        let message = result.unwrap_err();
        assert!(message.contains(if nvim.is_ok() {
            "0.11.0"
        } else {
            "permission denied"
        }));
        assert_eq!(calls.get(), 0);
    }
}

#[test]
fn bad_story_costs_one_call_and_opens_nothing() {
    let (dir, worker) = snapshots();
    let evidence = pinned(dir.path(), &worker);
    let calls = std::cell::Cell::new(0);
    let opens = std::cell::Cell::new(0);
    let result = run_with(
        &evidence.evidence,
        Some("GUZ-1"),
        || Ok("0.12.5".to_owned()),
        |_| {
            calls.set(calls.get() + 1);
            Ok("not a story".to_owned())
        },
        |_| {
            opens.set(opens.get() + 1);
            Ok(())
        },
    );
    assert!(result.is_err());
    assert_eq!(calls.get(), 1);
    assert_eq!(opens.get(), 0);
}

#[test]
fn late_player_gets_no_bytes() {
    use std::io::Read;
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let deadline = Instant::now();
    let mut transfer = player::Transfer::new(dir.path(), b"checked bundle", deadline).unwrap();
    let (mut client, mut server) = UnixStream::pair().unwrap();
    assert!(transfer
        .deliver(&mut server, deadline + Duration::from_secs(1))
        .is_err());
    drop(server);
    let mut bytes = Vec::new();
    client.read_to_end(&mut bytes).unwrap();
    assert!(bytes.is_empty());
}

#[test]
fn duplicate_player_accept_never_transfers_twice() {
    use std::io::Read;
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let now = Instant::now();
    let mut transfer =
        player::Transfer::new(dir.path(), b"checked bundle", now + Duration::from_secs(10))
            .unwrap();
    let (mut client, mut server) = UnixStream::pair().unwrap();
    transfer.deliver(&mut server, now).unwrap();
    drop(server);
    let mut bytes = Vec::new();
    client.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"checked bundle");
    let (mut client, mut server) = UnixStream::pair().unwrap();
    assert!(transfer.deliver(&mut server, now).is_err());
    drop(server);
    bytes.clear();
    client.read_to_end(&mut bytes).unwrap();
    assert!(bytes.is_empty());
}

#[test]
fn disconnect_cleans_player_runtime() {
    use std::io::Read;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let runtime = dir.path().join("runtime");
    std::fs::create_dir(&runtime).unwrap();
    let now = Instant::now();
    let deadline = now + Duration::from_secs(10);
    let mut transfer = player::Transfer::new(&runtime, b"checked bundle", deadline).unwrap();
    let socket = runtime.join("s");
    let listener = UnixListener::bind(&socket).unwrap();
    let mut client = UnixStream::connect(socket).unwrap();
    client.shutdown(std::net::Shutdown::Write).unwrap();
    assert!(player::handoff(&listener, &mut transfer, deadline).is_err());
    let mut bytes = Vec::new();
    client.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"checked bundle");
    transfer.cancel().unwrap();
    assert!(!runtime.exists());
}

#[test]
fn early_ok_survives_client_write_shutdown() {
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let socket = dir.path().join("s");
    let listener = UnixListener::bind(&socket).unwrap();
    let mut client = UnixStream::connect(socket).unwrap();
    client.write_all(b"OK").unwrap();
    client.shutdown(std::net::Shutdown::Write).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut transfer = player::Transfer::new(dir.path(), b"checked bundle", deadline).unwrap();
    let result = player::handoff(&listener, &mut transfer, deadline);
    assert!(result.is_ok(), "{result:?}");
    let mut bytes = Vec::new();
    client.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"checked bundle");
}

#[test]
fn nonblocking_listener_waits_for_delayed_ack() {
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("s");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let peer = std::thread::spawn(move || {
        let mut stream = UnixStream::connect(socket).unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        std::thread::park_timeout(Duration::from_millis(100));
        let _ = stream.write_all(b"OK");
        bytes
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut transfer = player::Transfer::new(dir.path(), b"checked bundle", deadline).unwrap();
    let result = player::handoff(&listener, &mut transfer, deadline);
    let bytes = peer.join().unwrap();
    assert_eq!(bytes, b"checked bundle");
    assert!(result.is_ok(), "{result:?}");
}

#[test]
fn log_collection_skips_invalid_entries_and_keeps_matching_results() {
    let (dir, worker) = snapshots();
    let mut evidence = pinned(dir.path(), &worker);
    let logs = dir.path().join("plans/GUZ-1/logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("a-invalid.log"), [0xff]).unwrap();
    std::fs::write(
        logs.join("b-wrong.log"),
        "revision: wrong\ntest wrong ... ok\n",
    )
    .unwrap();
    std::fs::write(logs.join("c-no-revision.log"), "test missing ... ok\n").unwrap();
    std::fs::write(
        logs.join("d-valid.log"),
        format!(
            "revision: {}\ntest matching ... ok\n",
            evidence.evidence.after.split_whitespace().next().unwrap()
        ),
    )
    .unwrap();
    std::os::unix::fs::symlink(logs.join("d-valid.log"), logs.join("e-link.log")).unwrap();
    source::gather_logs(&mut evidence, &dir.path().join("plans"), "GUZ-1").unwrap();
    assert_eq!(evidence.evidence.logs.len(), 1);
    assert_eq!(evidence.evidence.logs[0].name, "matching");
}

#[test]
fn log_collection_surfaces_directory_errors() {
    let (dir, worker) = snapshots();
    let mut evidence = pinned(dir.path(), &worker);
    let ticket = dir.path().join("plans/GUZ-1");
    std::fs::create_dir_all(&ticket).unwrap();
    std::fs::write(ticket.join("logs"), "not a directory").unwrap();
    assert!(source::gather_logs(&mut evidence, &dir.path().join("plans"), "GUZ-1").is_err());
}

#[test]
fn oversized_serialized_prompt_reports_bytes_limit_and_diff_before_spend() {
    let (dir, worker) = snapshots();
    let evidence = pinned(dir.path(), &worker);
    let brief = source::brief(&dir.path().join("plans"), "GUZ-1").unwrap();
    let baseline = source::prompt("Title", "", &evidence, &brief).unwrap();
    let body = "x".repeat(128 * 1024);
    let error = source::prompt("Title", &body, &evidence, &brief).unwrap_err();
    assert!(
        error.contains(&(baseline.len() + body.len()).to_string()),
        "{error}"
    );
    assert!(error.contains("131072"), "{error}");
    assert!(error.contains("/diff worker A"), "{error}");
}

#[test]
fn skipped_secret_is_disclosed_without_exposing_content() {
    let (dir, worker) = snapshots();
    let repo = dir.path().join("repo");
    let store = dir.path().join("store");
    std::fs::write(repo.join("pricing.env"), "password=private_marker_123\n").unwrap();
    let snapshots =
        ralph_server::snapshot::Snapshotter::open(&store, &repo, ralph_core::snapshot::CHAT_OWNER)
            .unwrap();
    snapshots.snapshot("refs/ralph/workers/A/turn-2").unwrap();
    let pinned = pinned(dir.path(), &worker);
    let mut chat = Vec::new();
    pinned.write_skips(&mut chat).unwrap();
    let chat = String::from_utf8(chat).unwrap();
    let notices = pinned.viewer_notices(false);
    assert!(chat.contains("Skipped pricing.env: possible secret"));
    assert!(notices
        .iter()
        .any(|notice| notice.contains("Skipped pricing.env: possible secret")));
    let brief = source::brief(&dir.path().join("plans"), "GUZ-1").unwrap();
    let prompt = source::prompt("Title", "body", &pinned, &brief).unwrap();
    for text in [chat.as_str(), &notices.join("\n"), prompt.as_str()] {
        assert!(!text.contains("private_marker_123"));
        assert!(!text.contains("password="));
    }
}

#[test]
fn later_turn_preserves_pinned_evidence_and_discloses_movement() {
    let (dir, worker) = snapshots();
    let pinned = pinned(dir.path(), &worker);
    let old = pinned
        .evidence
        .files
        .iter()
        .find(|file| file.path == "file.txt")
        .unwrap()
        .after
        .clone();
    let repo = dir.path().join("repo");
    let store = dir.path().join("store");
    std::fs::write(repo.join("file.txt"), "newer turn\n").unwrap();
    let snapshots =
        ralph_server::snapshot::Snapshotter::open(&store, &repo, ralph_core::snapshot::CHAT_OWNER)
            .unwrap();
    snapshots.snapshot("refs/ralph/workers/A/turn-2").unwrap();
    assert!(pinned.recheck().is_err());
    let moved = pinned.recheck_after_spend().unwrap();
    assert!(moved);
    let notices = pinned.viewer_notices(moved);
    assert!(notices.iter().any(|notice| notice
        == &format!(
            "Worker has moved on since {}.",
            &pinned.evidence.after.split_whitespace().next().unwrap()[..8]
        )));
    assert_eq!(
        pinned
            .evidence
            .files
            .iter()
            .find(|file| file.path == "file.txt")
            .unwrap()
            .after,
        old
    );
    assert_eq!(old.as_deref(), Some("snapshot content\n"));
}

#[test]
fn changed_worker_identity_is_rejected_after_spend() {
    let (dir, worker) = snapshots();
    let pinned = pinned(dir.path(), &worker);
    let record = ralph_core::worker::spawn_record_path(&dir.path().join("store"), "A");
    std::fs::write(record, r#"{"ticket":"GUZ-2","tracker":"linear","at":2}"#).unwrap();
    assert!(pinned.recheck_after_spend().is_err());
}
