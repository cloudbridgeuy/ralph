use super::{
    drop_precheck, drop_thread, label_in, merge_precheck, merge_thread, read_meta, thread_dir,
    thread_workers, write_meta,
};
use crate::chat::schedule::answer_below_notices;
use crate::chat::thread_cmd::{merge_line, record_cli_merge};
use crate::cli::MERGE_TIMEOUT_SECS;
use crate::{run_curator, Curator};
use ralph_core::chat_memory::CallSite;
use ralph_core::chat_status::Listed;
use ralph_core::chat_thread::{AutoMode, ThreadId, ThreadLabel};
use ralph_core::chat_thread_auto::{
    clear_closed, close_decision, settle_ask, settle_busy, settle_done, settle_kept,
    settle_refused, with_refusal, PendingClose, Refusal, RefusalReason,
};
use ralph_core::serve_close::Consent;
use ralph_server::chat::settle::pending;
use ralph_server::warn::warn_if_err;
use ralph_server::worker_mcp::Inbox;
use std::path::Path;

pub(in crate::chat) fn scan(main: &Path, inbox: &Inbox) -> bool {
    warn_if_err(
        inbox.drain_closes(),
        "Failed to clear thread-closed reports",
    );
    let messages = settle(
        main,
        &mut |question: &str| {
            let line = answer_below_notices(&format!("{question} "));
            if line.is_some() {
                println!();
            }
            line
        },
        &mut curator(main),
        &|name: &ThreadId| thread_workers(main, name),
    );
    messages.iter().for_each(|message| println!("{message}"));
    !messages.is_empty()
}

pub(crate) fn curator(main: &Path) -> impl FnMut(&ThreadId, &str) -> Result<String, String> + '_ {
    move |name: &ThreadId, prompt: &str| {
        let dir = thread_dir(main, name);
        let curator = Curator {
            kind: CallSite::Merge,
            store: &dir,
            run: None,
            timeout: MERGE_TIMEOUT_SECS,
        };
        run_curator(prompt, &curator)
    }
}

pub(super) fn settle(
    main: &Path,
    ask: &mut impl FnMut(&str) -> Option<String>,
    curate: &mut impl FnMut(&ThreadId, &str) -> Result<String, String>,
    running_of: &impl Fn(&ThreadId) -> Vec<Listed>,
) -> Vec<String> {
    pending(main)
        .into_iter()
        .map(|close| settle_one(main, &close, ask, curate, running_of))
        .collect()
}

pub(crate) fn settle_one(
    main: &Path,
    close: &PendingClose,
    ask: &mut impl FnMut(&str) -> Option<String>,
    curate: &mut impl FnMut(&ThreadId, &str) -> Result<String, String>,
    running_of: &impl Fn(&ThreadId) -> Vec<Listed>,
) -> String {
    let name = &close.name;
    let label = label_in(&thread_dir(main, name), name);
    let named = label.with_id(name.as_str());
    let question = settle_ask(&named, close.auto);
    if close_decision(|| ask(&question)) != Some(Consent::Yes) {
        clear_mark(main, name);
        return settle_kept(&named);
    }
    let done = match close.auto {
        AutoMode::Merge => merge(main, name, &label, curate, running_of),
        AutoMode::Drop => drop_precheck(main, name, &running_of(name)).and_then(|()| {
            println!("{}", settle_busy(&named, close.auto));
            drop_thread(main, name, || running_of(name))
                .map(|dropped| settle_done(&named, close.auto, &dropped.to_string()))
                .map_err(|refused| refused.line(&label))
        }),
    };
    done.unwrap_or_else(|reason| {
        let reason = RefusalReason::new(&reason);
        mark_refused(
            main,
            name,
            Refusal {
                reason: reason.clone(),
            },
        );
        settle_refused(&named, name, close.auto, &reason)
    })
}

fn merge(
    main: &Path,
    name: &ThreadId,
    label: &ThreadLabel,
    curate: &mut impl FnMut(&ThreadId, &str) -> Result<String, String>,
    running_of: &impl Fn(&ThreadId) -> Vec<Listed>,
) -> Result<String, String> {
    merge_precheck(main, name, &running_of(name))?;
    let named = label.with_id(name.as_str());
    println!("{}", settle_busy(&named, AutoMode::Merge));
    let message = merge_thread(main, name, || running_of(name), &mut |prompt: &str| {
        curate(name, prompt)
    })?;
    let output = settle_done(&named, AutoMode::Merge, &message);
    record_cli_merge(main, name, label, &merge_line(name, false), &output);
    Ok(output)
}

fn clear_mark(main: &Path, name: &ThreadId) {
    let dir = thread_dir(main, name);
    let cleared = read_meta(&dir).ok().and_then(|meta| clear_closed(&meta));
    if let Some(meta) = cleared {
        warn_if_err(write_meta(&dir, &meta), "Failed to clear the closed mark");
    }
}

fn mark_refused(main: &Path, name: &ThreadId, refusal: Refusal) {
    let dir = thread_dir(main, name);
    if let Ok(meta) = read_meta(&dir) {
        warn_if_err(
            write_meta(&dir, &with_refusal(&meta, refusal)),
            "Failed to record the refusal",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::send_it::tests::held::monitor;
    use crate::chat::thread::tests::{forked, name};
    use crate::chat::thread::{read_meta, thread_dir, write_meta};
    use ralph_core::chat_thread::{AutoMode, ThreadLabel, ThreadMeta};
    use ralph_core::chat_thread_auto::{thread_closed_report, PendingClose};
    use ralph_core::inbox::Selection;
    use ralph_core::worker::HarnessId;
    use ralph_server::chat::memory::Store;
    use std::path::PathBuf;

    fn closed_auth(auto: AutoMode) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let (root, main, dir) = forked();
        let meta = ThreadMeta {
            auto: Some(auto),
            closed: true,
            ..read_meta(&dir).unwrap()
        };
        write_meta(&dir, &meta).unwrap();
        (root, main, dir)
    }

    struct Run {
        asked: Vec<String>,
        curated: usize,
        messages: Vec<String>,
    }

    fn run(main: &Path, answer: Option<&str>, running: &[&str]) -> Run {
        let mut asked = Vec::new();
        let mut curated = 0;
        let running: Vec<Listed> = running
            .iter()
            .map(|id| Listed::headless(id, HarnessId::Claude))
            .collect();
        let messages = settle(
            main,
            &mut |question: &str| {
                asked.push(question.to_string());
                answer.map(str::to_string)
            },
            &mut |thread: &ThreadId, _: &str| {
                curated += 1;
                Ok(format!("done #{thread}:0"))
            },
            &|_: &ThreadId| running.clone(),
        );
        Run {
            asked,
            curated,
            messages,
        }
    }

    #[test]
    fn yes_merges_with_one_curator_call_and_one_question() {
        let (_root, main, dir) = closed_auth(AutoMode::Merge);
        let log_before = Store::new(main.clone()).log_len().unwrap();
        let ran = run(&main, Some("y"), &[]);
        assert_eq!(
            ran.asked,
            ["merge auth into main? 1 curator call, up to 3 [y/n]"]
        );
        assert_eq!(ran.curated, 1);
        let merged = read_meta(&dir).unwrap().merged.unwrap();
        assert_eq!(merged.digest, "done #auth:0");
        assert_eq!(Store::new(main.clone()).log_len().unwrap(), log_before + 1);
        assert!(ran.messages.iter().any(|m| m.contains("done #auth:0")));
        let again = run(&main, Some("y"), &[]);
        assert!(again.asked.is_empty());
        assert_eq!(again.curated, 0);
    }

    #[test]
    fn yes_drops_the_thread_with_one_question() {
        let (_root, main, dir) = closed_auth(AutoMode::Drop);
        let ran = run(&main, Some("yes"), &[]);
        assert_eq!(ran.asked, ["drop auth? [y/n]"]);
        assert_eq!(ran.curated, 0);
        assert!(!dir.exists());
        assert!(run(&main, Some("y"), &[]).asked.is_empty());
    }

    #[test]
    fn anything_but_yes_keeps_the_thread_and_clears_the_mark() {
        for answer in [Some("n"), None, Some("maybe")] {
            let (_root, main, dir) = closed_auth(AutoMode::Merge);
            let log = Store::new(dir.clone()).log_len().unwrap();
            let ran = run(&main, answer, &[]);
            assert_eq!(ran.asked.len(), 1);
            assert_eq!(ran.curated, 0);
            let meta = read_meta(&dir).unwrap();
            assert_eq!((meta.closed, meta.auto), (false, Some(AutoMode::Merge)));
            assert_eq!(meta.merged, None);
            assert_eq!(Store::new(dir).log_len().unwrap(), log);
            assert!(run(&main, Some("y"), &[]).asked.is_empty());
        }
    }

    fn run_lines(main: &Path, lines: &[&str]) -> (Vec<String>, Vec<String>) {
        let mut asked = Vec::new();
        let messages = settle(
            main,
            &mut |question: &str| {
                let line = lines.get(asked.len()).map(|line| line.to_string());
                asked.push(question.to_string());
                line
            },
            &mut |thread: &ThreadId, _: &str| Ok(format!("done #{thread}:0")),
            &|_: &ThreadId| Vec::new(),
        );
        (asked, messages)
    }

    #[test]
    fn a_bare_enter_asks_the_same_question_again() {
        let (_root, main, dir) = closed_auth(AutoMode::Merge);
        let (asked, _) = run_lines(&main, &["\n", "\n", "y\n"]);
        assert_eq!(asked, vec![settle_ask("auth", AutoMode::Merge); 3]);
        assert!(read_meta(&dir).unwrap().merged.is_some());
    }

    #[test]
    fn the_end_of_input_after_a_bare_enter_keeps_the_thread() {
        let (_root, main, dir) = closed_auth(AutoMode::Drop);
        let (asked, messages) = run_lines(&main, &["\n"]);
        assert_eq!(asked.len(), 2);
        assert_eq!(messages, ["kept auth"]);
        assert!(!read_meta(&dir).unwrap().closed);
    }

    #[test]
    fn a_refused_merge_keeps_the_thread_and_names_the_manual_command() {
        let (_root, main, dir) = closed_auth(AutoMode::Merge);
        let held = Store::new(dir.clone()).claim_chat().unwrap().unwrap();
        let ran = run(&main, Some("y"), &[]);
        drop(held);
        assert_eq!(ran.asked.len(), 1);
        assert_eq!(ran.curated, 0);
        let said = ran.messages.join("\n");
        assert!(said.contains("in use"), "{said}");
        assert!(said.contains("ralph thread merge auth"), "{said}");
        let meta = read_meta(&dir).unwrap();
        assert_eq!((meta.closed, meta.merged), (false, None));
    }

    #[test]
    fn a_refused_drop_keeps_the_thread_and_names_the_manual_command() {
        let (_root, main, dir) = closed_auth(AutoMode::Drop);
        let ran = run(&main, Some("y"), &["w1"]);
        let said = ran.messages.join("\n");
        assert!(said.contains("has workers (w1)"), "{said}");
        assert!(said.contains("ralph thread drop auth"), "{said}");
        assert!(dir.exists());
        assert!(!read_meta(&dir).unwrap().closed);
    }

    #[test]
    fn a_refused_merge_is_recorded_in_the_thread_file() {
        let (_root, main, dir) = closed_auth(AutoMode::Merge);
        let held = Store::new(dir.clone()).claim_chat().unwrap().unwrap();
        run(&main, Some("y"), &[]);
        drop(held);
        let meta = read_meta(&dir).unwrap();
        let refusal = meta.refused.unwrap();
        assert!(refusal.reason.headline().contains("in use"));
        assert!(!meta.closed);
    }

    #[test]
    fn a_refused_drop_is_recorded_in_the_thread_file() {
        let (_root, main, dir) = closed_auth(AutoMode::Drop);
        run(&main, Some("y"), &["w1"]);
        let meta = read_meta(&dir).unwrap();
        let refusal = meta.refused.unwrap();
        assert!(refusal.reason.headline().contains("has workers (w1)"));
        assert!(!meta.closed);
    }

    #[test]
    fn a_declined_close_records_no_refusal() {
        let (_root, main, dir) = closed_auth(AutoMode::Merge);
        run(&main, Some("n"), &[]);
        assert_eq!(read_meta(&dir).unwrap().refused, None);
    }

    #[test]
    fn nothing_pending_asks_nothing() {
        let (_root, main, dir) = forked();
        let ran = run(&main, Some("y"), &[]);
        assert!(ran.asked.is_empty() && ran.messages.is_empty());
        assert_eq!(ran.curated, 0);
        assert!(dir.exists());
        let empty = tempfile::tempdir().unwrap();
        assert!(run(empty.path(), Some("y"), &[]).asked.is_empty());
        assert!(thread_dir(&main, &name("auth")).exists());
    }

    #[test]
    fn a_main_store_with_a_closed_auto_thread_has_that_pending_close() {
        let (_root, main, _dir) = closed_auth(AutoMode::Drop);
        assert_eq!(
            pending(&main),
            [PendingClose {
                name: name("auth"),
                label: ralph_core::chat_thread::ThreadLabel::of(&name("auth")),
                auto: AutoMode::Drop
            }]
        );
        let (_root, main, _dir) = forked();
        assert!(pending(&main).is_empty());
    }

    #[test]
    fn a_thread_chat_store_has_no_pending_close() {
        let (_root, _main, dir) = closed_auth(AutoMode::Merge);
        assert!(pending(&dir).is_empty());
    }

    #[test]
    fn refresh_clears_closes_after_settle() {
        let (_root, main, _dir) = closed_auth(AutoMode::Drop);
        let monitor = monitor(&main);
        monitor.refresh(ralph_server::chat::monitor::RefreshScope::Fast);
        assert_eq!(monitor.status().closes.len(), 1);
        run(&main, Some("y"), &[]);
        monitor.refresh(ralph_server::chat::monitor::RefreshScope::Fast);
        assert!(monitor.status().closes.is_empty());
    }

    #[test]
    fn a_close_report_is_never_drained_into_a_turn() {
        let dir = tempfile::tempdir().unwrap();
        let monitor = monitor(dir.path());
        let closed =
            thread_closed_report(&name("auth"), AutoMode::Merge, chrono::DateTime::UNIX_EPOCH);
        monitor.inbox.post(&closed, 0).unwrap();
        assert!(monitor
            .drain(Selection::All, ralph_core::inbox_history::Fate::Sent)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_refusal_reason_names_the_label_not_the_id() {
        let (_root, main, dir) = closed_auth(AutoMode::Merge);
        let meta = ThreadMeta {
            name: Some(ralph_core::chat_thread::ThreadLabel::parse("login-rework").unwrap()),
            ..read_meta(&dir).unwrap()
        };
        write_meta(&dir, &meta).unwrap();
        settle(
            &main,
            &mut |_: &str| Some("y".to_string()),
            &mut |_: &ThreadId, _: &str| Err("curator down".to_string()),
            &|_: &ThreadId| Vec::new(),
        );
        let headline = read_meta(&dir)
            .unwrap()
            .refused
            .unwrap()
            .reason
            .headline()
            .to_string();
        assert!(
            headline.contains("thread login-rework was not merged"),
            "{headline}"
        );
        assert!(!headline.contains("auth"), "{headline}");
    }

    fn labelled(auto: AutoMode) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let (root, main, dir) = closed_auth(auto);
        let meta = ThreadMeta {
            name: Some(ralph_core::chat_thread::ThreadLabel::parse("login-rework").unwrap()),
            ..read_meta(&dir).unwrap()
        };
        write_meta(&dir, &meta).unwrap();
        (root, main, dir)
    }

    fn stored_reason(dir: &Path) -> String {
        read_meta(dir)
            .unwrap()
            .refused
            .unwrap()
            .reason
            .headline()
            .to_string()
    }

    fn names_label_only(text: &str) {
        assert!(text.contains("login-rework"), "{text}");
        assert!(!text.contains("auth"), "{text}");
    }

    #[test]
    fn a_workers_refusal_names_the_label_for_merge_and_drop() {
        for auto in [AutoMode::Merge, AutoMode::Drop] {
            let (_root, main, dir) = labelled(auto);
            let ran = run(&main, Some("y"), &["w1"]);
            assert!(
                ran.messages.join("\n").contains("has"),
                "{:?}",
                ran.messages
            );
            names_label_only(&stored_reason(&dir));
        }
    }

    #[test]
    fn an_in_use_refusal_names_the_label_for_merge_and_drop() {
        for auto in [AutoMode::Merge, AutoMode::Drop] {
            let (_root, main, dir) = labelled(auto);
            let held = Store::new(dir.clone()).claim_chat().unwrap().unwrap();
            run(&main, Some("y"), &[]);
            drop(held);
            let reason = stored_reason(&dir);
            assert!(reason.contains("in use"), "{reason}");
            names_label_only(&reason);
        }
    }

    #[test]
    fn an_already_merged_refusal_names_the_label() {
        let (_root, main, dir) = labelled(AutoMode::Merge);
        let meta = ThreadMeta {
            merged: Some(ralph_core::chat_thread::Merged {
                at: "2026-01-01T00:00:00Z".to_string(),
                digest: "d".to_string(),
                landed: None,
            }),
            ..read_meta(&dir).unwrap()
        };
        write_meta(&dir, &meta).unwrap();
        for text in [
            merge_precheck(&main, &name("auth"), &[]).unwrap_err(),
            drop_precheck(&main, &name("auth"), &[]).unwrap_err(),
        ] {
            assert!(text.contains("is merged"), "{text}");
            names_label_only(&text);
        }
    }

    #[test]
    fn a_saved_records_refusal_names_the_label() {
        let (_root, main, _dir) = labelled(AutoMode::Merge);
        let text = merge_precheck(
            &main,
            &name("auth"),
            &[Listed::headless("w1", HarnessId::Claude)],
        )
        .unwrap_err();
        assert!(text.contains("has"), "{text}");
        names_label_only(&text);
    }

    #[test]
    fn a_declined_close_asks_and_keeps_by_label() {
        let (_root, main, _dir) = labelled(AutoMode::Merge);
        let ran = run(&main, Some("n"), &[]);
        assert_eq!(
            ran.asked,
            ["merge login-rework (auth) into main? 1 curator call, up to 3 [y/n]"]
        );
        assert_eq!(ran.messages, ["kept login-rework (auth)"]);
    }

    #[test]
    fn a_refused_close_keeps_by_label_and_retries_by_id() {
        let (_root, main, _dir) = labelled(AutoMode::Merge);
        let said = run(&main, Some("y"), &["w1"]).messages.join("\n");
        assert!(
            said.contains("merge of login-rework (auth) refused:"),
            "{said}"
        );
    }

    fn merged_named(label: &str) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let (root, main, dir) = closed_auth(AutoMode::Merge);
        let meta = ThreadMeta {
            name: Some(ThreadLabel::parse(label).unwrap()),
            ..read_meta(&dir).unwrap()
        };
        write_meta(&dir, &meta).unwrap();
        run(&main, Some("y"), &[]);
        (root, main, dir)
    }

    #[test]
    fn a_merged_thread_keeps_its_name() {
        let (_root, _main, dir) = merged_named("Auth work");
        assert!(read_meta(&dir).unwrap().merged.is_some());
        assert_eq!(
            read_meta(&dir).unwrap().name,
            Some(ThreadLabel::parse("Auth work").unwrap())
        );
        assert_eq!(label_in(&dir, &name("auth")).to_string(), "Auth work");
    }

    #[test]
    fn a_merged_thread_lists_by_name() {
        let (_root, main, _dir) = merged_named("Auth work");
        let rows = crate::chat::thread::rows(&main, &crate::chat::thread::ListProbe::idle(&|_| 0))
            .unwrap();
        assert_eq!(rows[0].name, "Auth work");
    }

    #[test]
    fn a_merged_name_can_be_taken_by_a_new_thread() {
        let (_root, main, _dir) = merged_named("telemetry");
        let typed = ralph_core::chat_thread::ThreadRef::parse("telemetry").unwrap();
        let fresh = crate::chat::thread::alloc::open_or_create(&main, &typed, false).unwrap();
        assert_ne!(fresh, name("auth"));
        let found =
            ralph_server::chat::thread::find(&main, &typed, ralph_core::chat_thread::Accepts::OPEN);
        assert_eq!(found, Ok(fresh));
    }
}
