use super::{read_meta, thread_dir, thread_facts, write_meta};
use crate::chat::session::store_dir;
use crate::chat::ChatExit;
use crate::cli::ChatCommand;
use ralph_core::chat_status::Listed;
use ralph_core::chat_thread::{close_guard, AutoMode, ThreadId, ThreadLabel, ThreadMeta};
use ralph_core::chat_thread_auto::{
    close_choice, close_plan, thread_closed_report, with_auto, CloseChoice, CloseEvent, ClosePlan,
};
use ralph_core::chat_thread_cmd::CLOSE_IN_MAIN;
use ralph_core::worker::INBOX_DIR;
use ralph_server::worker_mcp::Inbox;
use std::path::{Path, PathBuf};

pub(crate) fn label_in(dir: &Path, name: &ThreadId) -> ThreadLabel {
    read_meta(dir).map_or_else(|_| ThreadLabel::of(name), |meta| meta.label(name))
}

pub(crate) fn closes_on_exit(command: Option<&ChatCommand>) -> bool {
    !matches!(command, Some(ChatCommand::History(_)))
}

pub(crate) fn close_update(
    store_dir: &Path,
    thread: Option<&ThreadId>,
    flag: Option<AutoMode>,
    running_of: impl FnOnce() -> Vec<Listed>,
) -> Result<Option<ThreadMeta>, String> {
    let meta = thread
        .map(|name| read_meta(store_dir).map_err(|e| format!("could not close thread {name}: {e}")))
        .transpose()?;
    let stored = meta.as_ref().and_then(|meta| meta.auto);
    match close_choice(stored, flag, thread.is_none()) {
        CloseChoice::RefusedInMain => Err(CLOSE_IN_MAIN.to_string()),
        CloseChoice::Close(auto) => {
            if let Some(name) = thread {
                let facts = thread_facts(store_dir, &running_of());
                close_guard(&facts.workers)
                    .map_err(|refused| refused.line(&label_in(store_dir, name)))?;
            }
            Ok(meta.and_then(|meta| with_auto(&meta, Some(auto))))
        }
    }
}

pub(crate) fn record_exit(store: Option<PathBuf>, thread: Option<&ThreadId>, exit: &ChatExit) {
    let Some(name) = thread else { return };
    let event = match exit {
        ChatExit::Closed | ChatExit::ClosedToMain(..) => CloseEvent::Closed,
        ChatExit::Switch(..) => CloseEvent::Switched,
        ChatExit::Quit => CloseEvent::Other,
    };
    let result = store_dir(store)
        .map_err(|e| format!("Could not record the close of thread {name}: {e}"))
        .and_then(|main| {
            record_close(&main, name, event, chrono::Utc::now())
                .map_err(|e| close_record_failure(&main, name, &e))
        });
    if let Err(line) = result {
        eprintln!("{line}");
    }
}

fn close_record_failure(main: &Path, name: &ThreadId, error: &str) -> String {
    let label = label_in(&thread_dir(main, name), name);
    format!("Could not record the close of thread {label}: {error}")
}

pub(crate) fn record_close(
    main: &Path,
    name: &ThreadId,
    event: CloseEvent,
    at: chrono::DateTime<chrono::Utc>,
) -> Result<(), String> {
    if event == CloseEvent::Other {
        return Ok(());
    }
    let dir = thread_dir(main, name);
    let meta = read_meta(&dir).map_err(|e| e.to_string())?;
    let plan = close_plan(event, &meta);
    if plan == ClosePlan::Nothing {
        return Ok(());
    }
    let marked = write_meta(
        &dir,
        &ThreadMeta {
            closed: true,
            ..meta.clone()
        },
    )
    .map_err(|e| format!("could not mark it closed: {e}"));
    let posted = match (plan, meta.auto) {
        (ClosePlan::MarkAndReport, Some(auto)) => Inbox::new(main.join(INBOX_DIR))
            .post(&thread_closed_report(name, auto, at), 0)
            .map_err(|e| format!("could not post the report: {e}")),
        _ => Ok(()),
    };
    marked.and(posted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{HistoryArgs, HistoryTool};
    use ralph_core::chat_status::RunningWorker;
    use ralph_core::worker::{ChildState, HarnessId, Report, WorkerId};
    use std::fs;

    const HELD_BY_W1: &str =
        "thread side has workers (w1); close them from thread side's chat first.";

    fn name(s: &str) -> ThreadId {
        ThreadId::parse(s).unwrap()
    }

    fn thread_with(main: &Path, n: &str, auto: Option<AutoMode>) {
        let dir = thread_dir(main, &name(n));
        fs::create_dir_all(&dir).unwrap();
        let meta = ThreadMeta {
            name: None,
            base: 0,
            created: "t".to_string(),
            merged: None,
            parked: None,
            auto,
            model: None,
            closed: false,
            refused: None,
        };
        write_meta(&dir, &meta).unwrap();
    }

    fn running(id: &str) -> Vec<Listed> {
        vec![Listed::headless(id, HarnessId::Claude)]
    }

    fn closed(main: &Path, n: &str) -> bool {
        read_meta(&thread_dir(main, &name(n))).unwrap().closed
    }

    fn posted(main: &Path) -> Vec<Report> {
        let Ok(entries) = fs::read_dir(main.join(INBOX_DIR)) else {
            return Vec::new();
        };
        entries
            .map(|e| serde_json::from_slice(&fs::read(e.unwrap().path()).unwrap()).unwrap())
            .collect()
    }

    #[test]
    fn close_marks_and_leaves_an_unread_report_for_main() {
        let main = tempfile::tempdir().unwrap();
        thread_with(main.path(), "side", Some(AutoMode::Merge));
        record_close(
            main.path(),
            &name("side"),
            CloseEvent::Closed,
            "2026-01-01T00:00:00Z".parse().unwrap(),
        )
        .unwrap();
        assert!(closed(main.path(), "side"));
        let reports = posted(main.path());
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].status.as_str(), "thread-closed");
        assert_eq!(
            reports[0].text,
            "side closed \u{b7} Enter to merge or keep it"
        );
        assert!(!main.path().join(INBOX_DIR).join("inbox.json").exists());
    }

    #[test]
    fn switch_marks_without_a_report() {
        let main = tempfile::tempdir().unwrap();
        thread_with(main.path(), "side", Some(AutoMode::Drop));
        record_close(
            main.path(),
            &name("side"),
            CloseEvent::Switched,
            chrono::DateTime::UNIX_EPOCH,
        )
        .unwrap();
        assert!(closed(main.path(), "side"));
        assert!(posted(main.path()).is_empty());
    }

    #[test]
    fn other_exits_and_threads_without_auto_change_nothing() {
        let main = tempfile::tempdir().unwrap();
        thread_with(main.path(), "side", Some(AutoMode::Merge));
        thread_with(main.path(), "plain", None);
        record_close(
            main.path(),
            &name("side"),
            CloseEvent::Other,
            chrono::DateTime::UNIX_EPOCH,
        )
        .unwrap();
        record_close(
            main.path(),
            &name("plain"),
            CloseEvent::Closed,
            chrono::DateTime::UNIX_EPOCH,
        )
        .unwrap();
        assert!(!closed(main.path(), "side"));
        assert!(!closed(main.path(), "plain"));
        assert!(posted(main.path()).is_empty());
    }

    #[test]
    fn two_threads_write_two_reports_and_an_old_thread_json_is_read() {
        let main = tempfile::tempdir().unwrap();
        thread_with(main.path(), "one", Some(AutoMode::Merge));
        thread_with(main.path(), "two", Some(AutoMode::Drop));
        for n in ["one", "two"] {
            record_close(
                main.path(),
                &name(n),
                CloseEvent::Closed,
                "2026-01-01T00:00:00Z".parse().unwrap(),
            )
            .unwrap();
        }
        assert_eq!(posted(main.path()).len(), 2);
        let old = thread_dir(main.path(), &name("old"));
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("thread.json"), r#"{"base":0,"created":"t"}"#).unwrap();
        record_close(
            main.path(),
            &name("old"),
            CloseEvent::Closed,
            chrono::DateTime::UNIX_EPOCH,
        )
        .unwrap();
        assert!(!closed(main.path(), "old"));
    }

    #[test]
    fn close_stores_the_choice_then_the_exit_marks_and_reports() {
        let main = tempfile::tempdir().unwrap();
        thread_with(main.path(), "side", Some(AutoMode::Merge));
        let dir = thread_dir(main.path(), &name("side"));
        let flag = Some(AutoMode::Drop);
        let update = close_update(&dir, Some(&name("side")), flag, Vec::new)
            .unwrap()
            .unwrap();
        write_meta(&dir, &update).unwrap();
        record_close(
            main.path(),
            &name("side"),
            CloseEvent::Closed,
            chrono::DateTime::UNIX_EPOCH,
        )
        .unwrap();
        let meta = read_meta(&dir).unwrap();
        assert_eq!(meta.auto, Some(AutoMode::Drop));
        assert!(meta.closed);
        assert_eq!(
            posted(main.path())[0].text,
            "side closed \u{b7} Enter to drop or keep it"
        );
    }

    #[test]
    fn a_close_that_keeps_the_stored_choice_writes_nothing() {
        let main = tempfile::tempdir().unwrap();
        thread_with(main.path(), "side", Some(AutoMode::Drop));
        let dir = thread_dir(main.path(), &name("side"));
        assert_eq!(
            close_update(&dir, Some(&name("side")), None, Vec::new),
            Ok(None)
        );
    }

    #[test]
    fn a_close_with_a_running_worker_is_refused_with_the_drop_line() {
        let main = tempfile::tempdir().unwrap();
        thread_with(main.path(), "side", Some(AutoMode::Merge));
        let dir = thread_dir(main.path(), &name("side"));
        let flag = Some(AutoMode::Drop);
        assert_eq!(
            close_update(&dir, Some(&name("side")), flag, || running("w1")),
            Err(HELD_BY_W1.to_string())
        );
    }

    #[test]
    fn a_close_with_merge_or_no_flag_is_refused_while_a_worker_runs() {
        let main = tempfile::tempdir().unwrap();
        thread_with(main.path(), "side", Some(AutoMode::Merge));
        let dir = thread_dir(main.path(), &name("side"));
        for flag in [Some(AutoMode::Merge), None] {
            assert_eq!(
                close_update(&dir, Some(&name("side")), flag, || running("w1")),
                Err(HELD_BY_W1.to_string()),
                "{flag:?}"
            );
        }
    }

    #[test]
    fn a_live_worker_whose_id_does_not_parse_refuses_the_close() {
        let main = tempfile::tempdir().unwrap();
        thread_with(main.path(), "side", None);
        let dir = thread_dir(main.path(), &name("side"));
        let refusal =
            close_update(&dir, Some(&name("side")), None, || running("bad_id")).unwrap_err();
        assert!(refusal.contains("(bad_id)"), "{refusal}");
    }

    #[test]
    fn an_exited_worker_does_not_block_the_close() {
        let main = tempfile::tempdir().unwrap();
        thread_with(main.path(), "side", Some(AutoMode::Merge));
        let dir = thread_dir(main.path(), &name("side"));
        let exited = RunningWorker {
            child: ChildState::Exited,
            ..RunningWorker::headless(WorkerId::parse("gone").unwrap(), HarnessId::Claude)
        };
        assert_eq!(
            close_update(&dir, Some(&name("side")), None, || vec![Listed::Worker(
                exited
            )]),
            Ok(None)
        );
    }

    #[test]
    fn a_close_in_main_is_refused_before_workers_are_read() {
        let main = tempfile::tempdir().unwrap();
        assert_eq!(
            close_update(main.path(), None, None, || unreachable!()),
            Err(CLOSE_IN_MAIN.to_string())
        );
    }

    #[test]
    fn an_unreadable_thread_json_refuses_the_close() {
        let main = tempfile::tempdir().unwrap();
        let dir = thread_dir(main.path(), &name("ghost"));
        let refusal = close_update(&dir, Some(&name("ghost")), None, Vec::new).unwrap_err();
        assert!(refusal.contains("ghost"), "{refusal}");
    }

    #[test]
    fn history_does_not_close_a_thread() {
        let history = ChatCommand::History(HistoryArgs {
            stats: None,
            tool: Some(HistoryTool::Read),
            words: vec!["1".to_string()],
            cursor: None,
            tag: None,
            scope: None,
        });
        assert!(!closes_on_exit(Some(&history)));
    }

    #[test]
    fn a_plain_chat_closes_its_thread() {
        assert!(closes_on_exit(None));
    }

    #[test]
    fn an_other_close_on_a_missing_thread_does_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let result = record_close(
            tmp.path(),
            &name("ghost"),
            CloseEvent::Other,
            chrono::DateTime::UNIX_EPOCH,
        );
        assert_eq!(result, Ok(()));
        assert!(!thread_dir(tmp.path(), &name("ghost"))
            .join("thread.json")
            .exists());
    }

    #[test]
    fn a_failed_close_record_names_the_label() {
        let root = tempfile::tempdir().unwrap();
        let auth = ThreadId::parse("auth").unwrap();
        let meta = crate::chat::thread::ensure(root.path(), &auth).unwrap();
        let named = ThreadMeta {
            name: Some(ThreadLabel::parse("Auth work").unwrap()),
            ..meta
        };
        write_meta(&thread_dir(root.path(), &auth), &named).unwrap();
        assert_eq!(
            close_record_failure(root.path(), &auth, "disk full"),
            "Could not record the close of thread Auth work: disk full"
        );
    }
}
