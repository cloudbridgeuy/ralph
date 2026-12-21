use super::*;
use ralph_core::chat_hold::{hold_check, HoldCheck, HoldFilter};
use ralph_core::chat_status::Status;
use ralph_core::worker::{turn_outcome, working_path, NoticeSender, TurnOutcome};
use std::collections::BTreeSet;

fn touch(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "").unwrap();
}

#[test]
fn drop_worker_removes_its_queued_reports_and_logs_each() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = Inbox::new(dir.path().join("inbox"));
    for (worker, seq) in [("A", 1), ("B", 1), ("A", 2)] {
        let report = Report::from_worker(
            &WorkerId::parse(worker).unwrap(),
            format!("2026-11-10T13:00:0{seq}Z").parse().unwrap(),
            ReportStatus::Done,
            "t".to_string(),
        );
        inbox.post(&report, seq).unwrap();
    }
    let a = WorkerId::parse("A").unwrap();
    assert_eq!(inbox.drop_worker(&a).unwrap().entries.len(), 2);
    let left: Vec<String> = inbox
        .peek()
        .unwrap()
        .into_iter()
        .map(|r| r.from.to_string())
        .collect();
    assert_eq!(left, ["B"]);
    let log = fs::read_to_string(dir.path().join(DROP_LOG)).unwrap();
    assert_eq!(log.lines().count(), 2);
    assert!(inbox.drop_worker(&a).unwrap().entries.is_empty());
}

#[test]
fn a_notice_naming_many_workers_posts() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = Inbox::new(dir.path().join("inbox"));
    let workers = (0..100).map(|n| WorkerId::parse(&format!("worker-{n}")).unwrap());
    let from = NoticeSender::server(workers.collect()).unwrap();
    let report = Report::check(
        &from,
        chrono::DateTime::UNIX_EPOCH,
        "server ended".to_string(),
    );
    inbox.post(&report, 0).unwrap();
    assert_eq!(inbox.peek().unwrap(), [report]);
}

#[test]
fn report_lands_in_inbox_and_drains_once() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = Inbox::new(dir.path().join("inbox"));
    let call = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"report","arguments":{"status":"done","text":"hello"}}}"#;
    let mut out = Vec::new();
    run_stdio_server(
        "GUZ-1",
        &inbox,
        None,
        format!("{call}\n").as_bytes(),
        &mut out,
    )
    .unwrap();
    let reply: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(reply["result"]["isError"], false);
    assert!(dir.path().join("reported").join("GUZ-1").exists());

    assert_eq!(inbox.peek().unwrap().len(), 1);
    let reports = inbox
        .drain(Selection::All, ralph_core::inbox_history::Fate::Sent)
        .unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].from.to_string(), "GUZ-1");
    assert_eq!(reports[0].text, "hello\n\ntest comparison unavailable");
    assert!(inbox.peek().unwrap().is_empty());
}

fn report_call(id: u32, text: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"report","arguments":{{"status":"done","text":"{text}"}}}}}}"#
    )
}

fn replies(inbox: &Inbox, calls: &[String]) -> Vec<Value> {
    let mut out = Vec::new();
    let input = format!("{}\n", calls.join("\n"));
    run_stdio_server("GUZ-1", inbox, None, input.as_bytes(), &mut out).unwrap();
    String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn a_second_report_in_the_same_turn_is_refused_and_posts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = Inbox::new(dir.path().join("inbox")).once_per_turn(true);
    let out = replies(&inbox, &[report_call(1, "first"), report_call(2, "second")]);
    assert_eq!(out[0]["result"]["isError"], false);
    assert_eq!(out[1]["result"]["isError"], true);
    assert!(out[1]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Already reported this turn"));
    let reports = inbox
        .drain(Selection::All, ralph_core::inbox_history::Fate::Sent)
        .unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].text, "first\n\ntest comparison unavailable");
}

#[test]
fn a_report_after_the_turn_consumed_the_marker_is_delivered() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = Inbox::new(dir.path().join("inbox")).once_per_turn(true);
    replies(&inbox, &[report_call(1, "first")]);
    fs::remove_file(dir.path().join("reported").join("GUZ-1")).unwrap();
    let out = replies(&inbox, &[report_call(2, "next turn")]);
    assert_eq!(out[0]["result"]["isError"], false);
    assert_eq!(inbox.peek().unwrap().len(), 2);
}

#[test]
fn without_the_once_per_turn_flag_repeat_reports_still_post() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = Inbox::new(dir.path().join("inbox"));
    let out = replies(&inbox, &[report_call(1, "a"), report_call(2, "b")]);
    assert_eq!(out[1]["result"]["isError"], false);
    assert_eq!(inbox.peek().unwrap().len(), 2);
}

fn status_call(id: u32, text: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"set_status","arguments":{{"text":"{text}"}}}}}}"#
    )
}

#[test]
fn set_status_appends_to_the_file_without_touching_the_inbox() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = Inbox::new(dir.path().join("inbox"));
    let input = format!(
        "{}\n{}\n",
        status_call(1, "first"),
        status_call(2, "second")
    );
    let mut out = Vec::new();
    run_stdio_server("GUZ-1", &inbox, None, input.as_bytes(), &mut out).unwrap();
    let replies: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(replies.iter().all(|r| r["result"]["isError"] == false));
    assert_eq!(replies[1]["result"]["content"][0]["text"], "Status set.");

    let status = fs::read_to_string(status_path(dir.path(), "GUZ-1")).unwrap();
    let texts: Vec<_> = decode_statuses(&status)
        .into_iter()
        .map(|status| status.text)
        .collect();
    assert_eq!(texts, ["first", "second"]);
    let names: Vec<_> = fs::read_dir(dir.path().join("status"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["GUZ-1"]);
    assert!(inbox.peek().unwrap().is_empty());
    assert!(!dir.path().join("inbox").exists());
    assert!(!dir.path().join("reported").exists());
}

#[test]
fn set_status_keeps_only_the_last_five() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = Inbox::new(dir.path().join("inbox"));
    let input: String = (1..=7)
        .map(|n| format!("{}\n", status_call(n, &format!("step {n}"))))
        .collect();
    let mut out = Vec::new();
    run_stdio_server("GUZ-1", &inbox, None, input.as_bytes(), &mut out).unwrap();
    let status = fs::read_to_string(status_path(dir.path(), "GUZ-1")).unwrap();
    let texts: Vec<_> = decode_statuses(&status)
        .into_iter()
        .map(|status| status.text)
        .collect();
    assert_eq!(texts, ["step 3", "step 4", "step 5", "step 6", "step 7"]);
    assert_eq!(fs::read_dir(dir.path().join("status")).unwrap().count(), 1);
}

#[test]
fn set_status_starts_from_an_old_single_entry_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = status_path(dir.path(), "GUZ-1");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "2026-01-01T00:00:00+00:00\nold\n").unwrap();
    let inbox = Inbox::new(dir.path().join("inbox"));
    let input = format!("{}\n", status_call(1, "new"));
    let mut out = Vec::new();
    run_stdio_server("GUZ-1", &inbox, None, input.as_bytes(), &mut out).unwrap();
    let texts: Vec<_> = decode_statuses(&fs::read_to_string(&path).unwrap())
        .into_iter()
        .map(|status| status.text)
        .collect();
    assert_eq!(texts, ["old", "new"]);
}

#[test]
fn set_status_is_refused_after_close_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let inbox =
        Inbox::new(dir.path().join("inbox")).requiring_owner(Some(dir.path().join("owner-gone")));
    let mut out = Vec::new();
    let input = format!("{}\n", status_call(1, "late"));
    run_stdio_server("GUZ-1", &inbox, None, input.as_bytes(), &mut out).unwrap();
    let reply: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(reply["result"]["isError"], true);
    assert_eq!(
        reply["result"]["content"][0]["text"],
        "Could not set status: worker closed."
    );
    assert!(!dir.path().join("status").exists());
}

#[test]
fn set_status_works_while_the_owner_exists() {
    let dir = tempfile::tempdir().unwrap();
    let owner = dir.path().join("owner");
    fs::write(&owner, "").unwrap();
    let inbox = Inbox::new(dir.path().join("inbox")).requiring_owner(Some(owner));
    let mut out = Vec::new();
    let input = format!("{}\n", status_call(1, "ok"));
    run_stdio_server("GUZ-1", &inbox, None, input.as_bytes(), &mut out).unwrap();
    let reply: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(reply["result"]["isError"], false);
    assert!(status_path(dir.path(), "GUZ-1").exists());
}

#[test]
fn a_held_report_is_read_after_an_earlier_one_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = Inbox::new(dir.path().join("inbox"));
    for (seq, worker) in (0..).zip(["A", "B", "C"]) {
        let report = Report::from_worker(
            &WorkerId::parse(worker).unwrap(),
            chrono::DateTime::UNIX_EPOCH,
            ReportStatus::Done,
            format!("from {worker}"),
        );
        inbox.post(&report, seq).unwrap();
    }
    let check = hold_check(
        &HoldFilter::Source("B".to_string()),
        inbox.ledger().unwrap().entries(),
        &Status::default(),
        &BTreeSet::new(),
    );
    let HoldCheck::Item(held) = check else {
        panic!("no held report: {check:?}");
    };

    inbox.drop_report(Pick::At("1".parse().unwrap())).unwrap();
    let taken = inbox
        .drain(
            Selection::One(Pick::Id(held)),
            ralph_core::inbox_history::Fate::Sent,
        )
        .unwrap();

    let texts: Vec<String> = taken.into_iter().map(|report| report.text).collect();
    assert_eq!(texts, ["from B"]);
}

#[test]
fn drain_some_takes_only_that_position() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = Inbox::new(dir.path().join("inbox"));
    for (seq, text) in [(1, "one"), (2, "two")] {
        let report = Report::from_worker(
            &WorkerId::parse("A").unwrap(),
            format!("2026-01-01T00:00:0{seq}Z").parse().unwrap(),
            ReportStatus::Done,
            text.to_string(),
        );
        inbox.post(&report, seq).unwrap();
    }
    let taken = inbox
        .drain(
            Selection::One(Pick::At("2".parse().unwrap())),
            ralph_core::inbox_history::Fate::Sent,
        )
        .unwrap();
    assert_eq!(taken[0].text, "two");
    assert_eq!(inbox.peek().unwrap().len(), 1);
}

#[test]
fn drained_reports_leave_the_ledger_and_the_queue_restarts_at_one() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = Inbox::new(dir.path().join("inbox"));
    let post = |text: &str, seq| {
        let report = Report::from_worker(
            &WorkerId::parse("A").unwrap(),
            format!("2026-01-01T00:00:0{seq}Z").parse().unwrap(),
            ReportStatus::Done,
            text.to_string(),
        );
        inbox.post(&report, seq).unwrap();
    };
    post("one", 1);
    post("two", 2);
    assert_eq!(
        inbox
            .drain(Selection::All, ralph_core::inbox_history::Fate::Sent)
            .unwrap()
            .len(),
        2
    );
    post("three", 3);

    let queued = inbox.peek().unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].text, "three");
    assert!(inbox.pending().unwrap().is_empty());
    let value: Value =
        serde_json::from_slice(&fs::read(dir.path().join("inbox.json")).unwrap()).unwrap();
    assert_eq!(value["entries"].as_array().unwrap().len(), 1);
}

fn same_name_report(text: &str) -> Report {
    Report {
        from: ralph_core::worker::Sender::parse("schedule:a").unwrap(),
        at: "2026-01-01T00:00:00Z".parse().unwrap(),
        status: ralph_core::worker::ReportKind::Worker(ReportStatus::Blocked),
        text: text.to_string(),
    }
}

fn queued_texts(inbox: &Inbox) -> Vec<String> {
    inbox.peek().unwrap().into_iter().map(|r| r.text).collect()
}

#[test]
fn two_posts_with_one_file_name_both_reach_the_queue() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = Inbox::new(dir.path().join("inbox"));
    inbox.post(&same_name_report("one"), 0).unwrap();
    inbox.post(&same_name_report("two"), 0).unwrap();
    assert_eq!(queued_texts(&inbox), ["one", "two"]);
    assert_eq!(fs::read_dir(dir.path().join("inbox")).unwrap().count(), 0);
}

#[test]
fn a_post_that_reuses_a_queued_file_name_reaches_the_queue() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = Inbox::new(dir.path().join("inbox"));
    inbox.post(&same_name_report("one"), 0).unwrap();
    assert_eq!(queued_texts(&inbox), ["one"]);
    inbox.post(&same_name_report("two"), 0).unwrap();
    assert_eq!(queued_texts(&inbox), ["one", "two"]);
}

#[test]
fn a_report_removes_the_unreported_marker() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = Inbox::new(dir.path().join("inbox"));
    let unreported = unreported_path(dir.path(), "A");
    touch(&unreported);
    inbox.mark_reported("A").unwrap();
    assert!(!unreported.exists());
    assert!(reported_path(dir.path(), "A").exists());
}

#[test]
fn a_report_after_a_missed_turn_end_clears_waiting() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let inbox = Inbox::new(dir.path().join("inbox"));
    let waiting = waiting_path(dir.path(), "A");
    touch(&waiting);
    let input = report_call(1, "landed");
    run_stdio_server("A", &inbox, None, input.as_bytes(), &mut Vec::new())?;
    assert_eq!(queued_texts(&inbox).len(), 1);
    assert!(!waiting.exists(), "the delivered report left waiting/A");
    Ok(())
}

fn working_call(id: u32, text: &str) -> String {
    report_call(id, text).replace(r#""done""#, r#""working""#)
}

fn waking_inbox(store: &Path) -> Inbox {
    Inbox::new(store.join("inbox")).waking(WakeUp::AfterTurnEnd)
}

fn status_texts(store: &Path) -> Vec<String> {
    decode_statuses(&fs::read_to_string(status_path(store, "GUZ-1")).unwrap_or_default())
        .into_iter()
        .map(|status| status.text)
        .collect()
}

#[test]
fn working_posts_nothing_to_the_inbox() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path();
    let stale = [
        sent_path(store, "GUZ-1"),
        unreported_path(store, "GUZ-1"),
        waiting_path(store, "GUZ-1"),
    ];
    stale.iter().for_each(|path| touch(path));
    let out = replies(&waking_inbox(store), &[working_call(1, "tests run")]);
    assert_eq!(out[0]["result"]["isError"], false, "{}", out[0]);
    assert!(!store.join("inbox").exists());
    assert!(!store.join("inbox.json").exists());
    assert!(working_path(store, "GUZ-1").exists());
    assert!(stale.iter().all(|path| !path.exists()));
    assert_eq!(status_texts(store), ["tests run"]);
}

#[test]
fn done_after_working_in_one_turn_is_delivered() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = waking_inbox(dir.path());
    let out = replies(
        &inbox,
        &[working_call(1, "tests run"), report_call(2, "ok")],
    );
    assert_eq!(out[0]["result"]["isError"], false, "{}", out[0]);
    assert_eq!(out[1]["result"]["isError"], false, "{}", out[1]);
    assert_eq!(queued_texts(&inbox).len(), 1);
    assert!(!working_path(dir.path(), "GUZ-1").exists());
}

#[test]
fn a_long_working_text_is_cut_not_refused() {
    let dir = tempfile::tempdir().unwrap();
    let text = "é".repeat(500);
    let out = replies(&waking_inbox(dir.path()), &[working_call(1, &text)]);
    assert_eq!(out[0]["result"]["isError"], false, "{}", out[0]);
    assert_eq!(status_texts(dir.path()), ["é".repeat(120)]);
}

#[test]
fn an_agy_turn_that_reported_working_gets_no_reminder() {
    let dir = tempfile::tempdir().unwrap();
    replies(&waking_inbox(dir.path()), &[working_call(1, "tests run")]);
    let reported = reported_path(dir.path(), "GUZ-1").exists();
    assert_eq!(
        turn_outcome(Ok("end_turn"), reported, false, false, false),
        TurnOutcome::Reported
    );
}

#[test]
fn a_scheduled_run_stays_open_after_working() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = waking_inbox(dir.path());
    replies(&inbox, &[working_call(1, "tests run")]);
    let ends = crate::chat::scheduled_reports::ScheduledReports::default();
    ends.ingest(|| inbox.peek()).unwrap();
    assert!(ends.snapshot().is_empty());
}

#[test]
fn working_is_refused_after_close_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = waking_inbox(dir.path()).requiring_owner(Some(dir.path().join("claude/GUZ-1")));
    let out = replies(&inbox, &[working_call(1, "tests run")]);
    assert_eq!(
        out[0]["result"]["content"][0]["text"],
        "Could not deliver: worker closed."
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn a_report_removes_the_sent_marker() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = Inbox::new(dir.path().join("inbox"));
    let sent = sent_path(dir.path(), "A");
    touch(&sent);
    inbox.mark_reported("A").unwrap();
    assert!(!sent.exists());
}

#[test]
fn failed_red_replies_error() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let inbox = Inbox::new(dir.path().join("inbox"));
    let input = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"set_status","arguments":{"text":"failed","red":"assertion_failed"}}}"#;
    let mut out = Vec::new();
    run_stdio_server("A", &inbox, None, input.as_bytes(), &mut out)?;
    let reply: Value = serde_json::from_slice(&out)?;
    assert_eq!(reply["result"]["isError"], true);
    Ok(())
}

#[test]
fn bad_red_replies_error() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let inbox = Inbox::new(dir.path().join("inbox"));
    let input = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"set_status","arguments":{"text":"failed","red":"build_failed"}}}"#;
    let mut out = Vec::new();
    run_stdio_server("A", &inbox, None, input.as_bytes(), &mut out)?;
    let reply: Value = serde_json::from_slice(&out)?;
    assert_eq!(reply["result"]["isError"], true);
    Ok(())
}

#[test]
fn repeated_red_signals_save_distinct_refs_after_dropped_reply() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let repo = dir.path().join("repo");
    fs::create_dir(&repo)?;
    assert!(std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()?
        .success());
    let site = ralph_core::snapshot::WorkerSite {
        store: dir.path().join("store"),
        id: "A".into(),
        worktree: repo,
    };
    let changes = WorkerChanges::open(&site).ok_or_else(|| io::Error::other("open failed"))?;
    let inbox = Inbox::new(dir.path().join("inbox"));
    let input = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"set_status","arguments":{"text":"failed","red":"assertion_failed"}}}"#;
    let mut dropped = Vec::new();
    run_stdio_server("A", &inbox, Some(&changes), input.as_bytes(), &mut dropped)?;
    let mut retry = Vec::new();
    run_stdio_server("A", &inbox, Some(&changes), input.as_bytes(), &mut retry)?;
    let reply: Value = serde_json::from_slice(&retry)?;
    assert_eq!(reply["result"]["isError"], false);
    assert!(reply["result"]["content"][0]["text"]
        .as_str()
        .is_some_and(|text| text.contains("red 2 saved")));
    assert_eq!(
        changes.reds()?,
        [
            ralph_core::snapshot::RedNumber(1),
            ralph_core::snapshot::RedNumber(2)
        ]
    );
    Ok(())
}

#[test]
fn failed_diff_still_posts() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let inbox = Inbox::new(dir.path().join("inbox"));
    let mut out = Vec::new();
    let call = report_call(1, "done");
    run_stdio_server("A", &inbox, None, call.as_bytes(), &mut out)?;
    let reply: Value = serde_json::from_slice(&out)?;
    assert_eq!(reply["result"]["isError"], false);
    assert_eq!(inbox.peek()?[0].text, "done\n\ntest comparison unavailable");
    Ok(())
}

#[test]
fn binary_diff_still_posts() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let repo = dir.path().join("repo");
    fs::create_dir(&repo)?;
    assert!(std::process::Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&repo)
        .status()?
        .success());
    let site = ralph_core::snapshot::WorkerSite {
        store: dir.path().join("store"),
        id: "A".into(),
        worktree: repo.clone(),
    };
    let changes = WorkerChanges::open(&site).ok_or_else(|| io::Error::other("open failed"))?;
    fs::write(repo.join("tests.rs"), b"old\0")?;
    changes.snapshot_red()?;
    fs::write(repo.join("tests.rs"), b"new\0")?;
    let inbox = Inbox::new(dir.path().join("inbox"));
    let mut out = Vec::new();
    run_stdio_server(
        "A",
        &inbox,
        Some(&changes),
        report_call(1, "done").as_bytes(),
        &mut out,
    )?;
    let reply: Value = serde_json::from_slice(&out)?;
    assert_eq!(reply["result"]["isError"], false);
    assert!(inbox.peek()?[0]
        .text
        .contains("test comparison unavailable"));
    Ok(())
}

fn posted(inbox: &Inbox, worker: &str, seq: u64) -> Report {
    let report = Report::from_worker(
        &WorkerId::parse(worker).unwrap(),
        format!("2026-11-10T13:00:0{seq}Z").parse().unwrap(),
        ReportStatus::Done,
        worker.to_string(),
    );
    inbox.post(&report, seq).unwrap();
    report
}

fn left(inbox: &Inbox) -> Vec<(String, ralph_core::inbox_history::Fate)> {
    let (_, history) = inbox.with_history().unwrap();
    history
        .into_iter()
        .map(|gone| (gone.report.from.to_string(), gone.fate))
        .collect()
}

#[test]
fn a_sent_report_is_listed_as_sent() {
    use ralph_core::inbox_history::Fate;
    let dir = tempfile::tempdir().unwrap();
    let inbox = Inbox::new(dir.path().join("inbox"));
    posted(&inbox, "A", 1);
    posted(&inbox, "B", 2);
    inbox.drain(Selection::All, Fate::Sent).unwrap();
    assert_eq!(
        left(&inbox),
        [("A".to_string(), Fate::Sent), ("B".to_string(), Fate::Sent)]
    );
}

#[test]
fn a_dropped_report_is_listed_as_dropped() {
    use ralph_core::inbox_history::Fate;
    let dir = tempfile::tempdir().unwrap();
    let inbox = Inbox::new(dir.path().join("inbox"));
    posted(&inbox, "A", 1);
    posted(&inbox, "B", 2);
    inbox.drop_report(Pick::At("1".parse().unwrap())).unwrap();
    inbox.drop_worker(&WorkerId::parse("B").unwrap()).unwrap();
    assert_eq!(
        left(&inbox),
        [
            ("A".to_string(), Fate::Dropped),
            ("B".to_string(), Fate::Dropped)
        ]
    );
}

#[test]
fn a_thread_closed_notice_is_not_listed() {
    use ralph_core::chat_thread::{AutoMode, ThreadId};
    use ralph_core::chat_thread_auto::thread_closed_report;
    use ralph_core::inbox_history::Fate;
    let dir = tempfile::tempdir().unwrap();
    let inbox = Inbox::new(dir.path().join("inbox"));
    let closed = thread_closed_report(
        &ThreadId::parse("side").unwrap(),
        AutoMode::Merge,
        chrono::DateTime::UNIX_EPOCH,
    );
    inbox.post(&closed, 1).unwrap();
    posted(&inbox, "A", 2);
    inbox.drain(Selection::All, Fate::Sent).unwrap();
    assert_eq!(left(&inbox), [("A".to_string(), Fate::Sent)]);
}

#[test]
fn a_history_write_failure_does_not_block_the_send() {
    use ralph_core::inbox_history::Fate;
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("inbox-history.jsonl")).unwrap();
    let inbox = Inbox::new(dir.path().join("inbox"));
    let report = posted(&inbox, "A", 1);
    assert_eq!(inbox.drain(Selection::All, Fate::Sent).unwrap(), [report]);
    assert!(inbox.peek().unwrap().is_empty());
}
