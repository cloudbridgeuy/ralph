use ralph_core::chat_cell::{bang, Bang};
use ralph_core::chat_status::Route;
use ralph_core::chat_switch::SwitchRequest;
use ralph_core::chat_thread_cmd::{is_cell_command, QUEUED_SWITCH_NOTICE};
use ralph_server::chat::serve_proto::SendTarget;
use ralph_server::chat::turn::TurnOutcome;

const JOIN: &str = "\n\n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Queued {
    pub(super) target: SendTarget,
    pub(super) line: String,
}

impl Queued {
    pub(super) fn attached(line: impl Into<String>) -> Self {
        Self {
            target: SendTarget::Attached,
            line: line.into(),
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Queue {
    pub(super) entries: Vec<Queued>,
    pub(super) held: bool,
    pub(super) typed: String,
    pub(super) notes: Vec<String>,
}

pub(super) enum MidTurn {
    Run(Box<Route>),
    Check(SwitchRequest),
    Queue,
}

pub(super) fn at_once(route: Route) -> MidTurn {
    match route {
        Route::Switch {
            parsed: Ok(target), ..
        } => MidTurn::Check(target),
        route if route.runs_mid_turn() => MidTurn::Run(Box::new(route)),
        _ => MidTurn::Queue,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    Refused(String),
    Queued,
}

pub(super) fn switch_verdict(checked: Result<(), String>) -> Verdict {
    checked.map_or_else(Verdict::Refused, |()| Verdict::Queued)
}

impl Verdict {
    pub(super) fn keeps_line(&self) -> bool {
        matches!(self, Verdict::Queued)
    }

    pub(super) fn notice(&self) -> &str {
        match self {
            Verdict::Refused(refusal) => refusal,
            Verdict::Queued => QUEUED_SWITCH_NOTICE,
        }
    }
}

pub(super) fn take_notes(mut queue: Queue) -> (Vec<String>, Queue) {
    (std::mem::take(&mut queue.notes), queue)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum EditorExit {
    Submitted(String),
    BackOut(String),
    Closed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Resume,
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Decision {
    Send { text: String, rest: Vec<Queued> },
    Keep(Vec<Queued>),
}

pub(super) fn on_exit(mut queue: Queue, exit: EditorExit, target: SendTarget) -> (Queue, Action) {
    match exit {
        EditorExit::Submitted(text) => {
            if !text.trim().is_empty() {
                queue.entries.push(Queued { target, line: text });
            }
            (queue, Action::Resume)
        }
        EditorExit::BackOut(draft) => {
            if !draft.trim().is_empty() {
                queue.entries.push(Queued {
                    target,
                    line: draft,
                });
            }
            queue.held = true;
            (queue, Action::Resume)
        }
        EditorExit::Closed => (queue, Action::Resume),
        EditorExit::Cancelled => {
            queue.held = true;
            (queue, Action::Cancel)
        }
    }
}

pub(super) fn with_fix(mut queue: Queue, route: &Route) -> Queue {
    if let Route::Mistyped(typo) = route {
        queue.typed = typo.draft();
    }
    queue
}

pub(super) fn queued_marker(waiting: usize, queue: &Queue) -> Option<String> {
    let count = queue.entries.len();
    (count > waiting).then(|| format!("queued {count}"))
}

pub(super) fn lines(entries: &[Queued]) -> Vec<String> {
    entries.iter().map(|entry| entry.line.clone()).collect()
}

pub(super) fn merged(entries: &[Queued]) -> Option<String> {
    let lines: Vec<&str> = entries.iter().map(|entry| entry.line.as_str()).collect();
    (!lines.is_empty()).then(|| lines.join(JOIN))
}

pub(super) fn draft_with_queue(draft: Option<String>, entries: &[Queued]) -> Option<String> {
    match (draft, merged(entries)) {
        (Some(draft), Some(queued)) => Some(format!("{draft}{JOIN}{queued}")),
        (draft, queued) => draft.or(queued),
    }
}

pub(super) fn refused_draft(line: &str, carried: &[Queued], buffer: &str) -> String {
    let draft = draft_with_queue(Some(line.to_string()), carried);
    let typed = (!buffer.trim().is_empty()).then_some(buffer);
    draft_with_typed(draft, typed.unwrap_or_default()).unwrap_or_default()
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    Save(Vec<String>),
    Restore,
}

pub(super) fn refusal_action(
    terminated: bool,
    line: &str,
    carried: &[Queued],
    buffer: &str,
) -> Refusal {
    if !terminated {
        return Refusal::Restore;
    }
    let entries: Vec<Queued> = std::iter::once(Queued::attached(line))
        .chain(carried.iter().cloned())
        .collect();
    Refusal::Save(unsent_texts(&entries, buffer))
}

pub(super) fn unsent(queue: &Queue) -> Vec<String> {
    unsent_texts(&queue.entries, &queue.typed)
}

pub(super) fn unsent_texts(entries: &[Queued], typed: &str) -> Vec<String> {
    entries
        .iter()
        .map(|entry| entry.line.as_str())
        .chain(Some(typed))
        .filter(|text| !text.trim().is_empty())
        .map(str::to_string)
        .collect()
}

pub(super) fn exit_notice(count: usize, saved: bool) -> Option<String> {
    let outcome = if saved {
        "saved to history"
    } else {
        "not all saved to history"
    };
    match count {
        0 => None,
        1 => Some(format!("1 queued message not sent; {outcome}.")),
        n => Some(format!("{n} queued messages not sent; {outcome}.")),
    }
}

pub(super) fn draft_with_typed(draft: Option<String>, typed: &str) -> Option<String> {
    match (draft, typed) {
        (draft, "") => draft,
        (Some(draft), typed) => Some(format!("{draft}{JOIN}{typed}")),
        (None, typed) => Some(typed.to_string()),
    }
}

fn is_cell(entry: &str) -> bool {
    let line = entry.trim();
    matches!(bang(line), Bang::Send(_) | Bang::Local(_))
        || ralph_core::chat_help::Command::Tour.args(line).is_some()
        || is_cell_command(line)
        || ralph_core::chat_help::Command::Web.args(line).is_some()
        || ralph_core::chat_help::Command::Open.args(line).is_some()
}

pub(super) fn next_batch(mut entries: Vec<Queued>) -> Option<(Queued, Vec<Queued>)> {
    let size = match entries.first() {
        Some(first) if is_cell(&first.line) => 1,
        _ => entries
            .iter()
            .position(|entry| is_cell(&entry.line))
            .unwrap_or(entries.len()),
    };
    let rest = entries.split_off(size);
    let target = entries.first()?.target.clone();
    merged(&entries).map(|line| (Queued { target, line }, rest))
}

pub(super) fn decide(outcome: TurnOutcome, queue: Queue) -> Decision {
    let settled = matches!(outcome, TurnOutcome::Replied | TurnOutcome::Denied);
    if !settled || queue.held {
        return Decision::Keep(queue.entries);
    }
    match next_batch(queue.entries) {
        Some((sent, rest)) => Decision::Send {
            text: sent.line,
            rest,
        },
        None => Decision::Keep(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_status::{route_input, EmptySubmit};
    use std::collections::BTreeSet;

    fn texts(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    fn entries(items: &[&str]) -> Vec<Queued> {
        items.iter().map(|item| Queued::attached(*item)).collect()
    }

    fn queue(items: &[&str]) -> Queue {
        Queue {
            entries: entries(items),
            held: false,
            typed: String::new(),
            notes: Vec::new(),
        }
    }

    #[test]
    fn refused_draft_puts_the_line_then_the_queue() {
        assert_eq!(
            refused_draft("/thread bad", &entries(&["fix the test", "run it"]), ""),
            "/thread bad\n\nfix the test\n\nrun it"
        );
        assert_eq!(refused_draft("/thread main", &[], ""), "/thread main");
    }

    #[test]
    fn refused_draft_keeps_the_buffer_last() {
        assert_eq!(
            refused_draft("/thread bad", &entries(&["fix"]), "typed"),
            "/thread bad\n\nfix\n\ntyped"
        );
        assert_eq!(
            refused_draft("/thread main", &[], "typed"),
            "/thread main\n\ntyped"
        );
        assert_eq!(refused_draft("/thread main", &[], "  \n"), "/thread main");
    }

    #[test]
    fn terminated_refusal_saves_line_then_queue() {
        assert_eq!(
            refusal_action(true, "/thread merge x", &entries(&["a", "b"]), ""),
            Refusal::Save(texts(&["/thread merge x", "a", "b"]))
        );
    }

    #[test]
    fn terminated_refusal_saves_the_buffer_last() {
        assert_eq!(
            refusal_action(true, "/thread merge x", &entries(&["a"]), "typed"),
            Refusal::Save(texts(&["/thread merge x", "a", "typed"]))
        );
    }

    #[test]
    fn terminated_refusal_drops_a_blank_buffer() {
        assert_eq!(
            refusal_action(true, "/thread merge x", &[], "  \n"),
            Refusal::Save(texts(&["/thread merge x"]))
        );
    }

    #[test]
    fn live_refusal_restores_the_prompt() {
        assert_eq!(
            refusal_action(false, "/thread merge x", &entries(&["a"]), "typed"),
            Refusal::Restore
        );
    }

    #[test]
    fn each_queued_message_leaves_a_marker_and_stays_verbatim_in_order() {
        let texts = ["one", "a\n\n::: b", "/hold GUZ-1", "@w1 go\n@w2 stop"];
        let mut queue = Queue::default();
        let mut markers = Vec::new();
        for text in texts {
            let waiting = queue.entries.len();
            queue = on_exit(
                queue,
                EditorExit::Submitted(text.into()),
                SendTarget::Attached,
            )
            .0;
            markers.push(queued_marker(waiting, &queue));
        }
        assert_eq!(queue.entries, entries(&texts));
        assert_eq!(
            markers,
            ["queued 1", "queued 2", "queued 3", "queued 4"].map(|marker| Some(marker.to_string()))
        );
    }

    #[test]
    fn a_line_that_is_not_queued_leaves_no_marker() {
        let (queue, _) = on_exit(
            queue(&["a"]),
            EditorExit::Submitted(String::new()),
            SendTarget::Attached,
        );
        assert_eq!(queued_marker(1, &queue), None);
    }

    #[test]
    fn merges_in_typed_order_with_blank_line() {
        assert_eq!(
            merged(&entries(&["a", "b", "c"])),
            Some("a\n\nb\n\nc".to_string())
        );
    }

    #[test]
    fn merge_of_nothing_is_none() {
        assert_eq!(merged(&[]), None);
    }

    #[test]
    fn merge_of_one_entry_is_unchanged() {
        assert_eq!(
            merged(&entries(&["/skill x"])),
            Some("/skill x".to_string())
        );
    }

    #[test]
    fn submit_adds_entry_and_resumes() {
        let (queue, action) = on_exit(
            queue(&["a"]),
            EditorExit::Submitted("b".into()),
            SendTarget::Attached,
        );
        assert_eq!(queue.entries, entries(&["a", "b"]));
        assert_eq!(action, Action::Resume);
    }

    #[test]
    fn blank_submit_adds_nothing() {
        let (queue, action) = on_exit(
            queue(&["a"]),
            EditorExit::Submitted(" \n\t".into()),
            SendTarget::Attached,
        );
        assert_eq!(queue.entries, entries(&["a"]));
        assert_eq!(action, Action::Resume);
    }

    #[test]
    fn close_adds_nothing_and_resumes() {
        let (queue, action) = on_exit(queue(&["a"]), EditorExit::Closed, SendTarget::Attached);
        assert_eq!(queue.entries, entries(&["a"]));
        assert_eq!(action, Action::Resume);
    }

    #[test]
    fn cancel_keeps_entries_and_cancels() {
        let (queue, action) = on_exit(queue(&["a"]), EditorExit::Cancelled, SendTarget::Attached);
        assert_eq!(queue.entries, entries(&["a"]));
        assert!(queue.held);
        assert_eq!(action, Action::Cancel);
    }

    #[test]
    fn back_out_adds_the_draft_and_holds_the_queue() {
        let (queue, action) = on_exit(
            queue(&["a"]),
            EditorExit::BackOut("b".into()),
            SendTarget::Attached,
        );
        assert_eq!(queue.entries, entries(&["a", "b"]));
        assert!(queue.held);
        assert_eq!(action, Action::Resume);
    }

    #[test]
    fn back_out_with_a_blank_draft_adds_nothing() {
        let (queue, action) = on_exit(
            queue(&["a"]),
            EditorExit::BackOut(" \n".into()),
            SendTarget::Attached,
        );
        assert_eq!(queue.entries, entries(&["a"]));
        assert!(queue.held);
        assert_eq!(action, Action::Resume);
    }

    #[test]
    fn back_out_after_a_reply_prefills_instead_of_sending() {
        let (held, _) = on_exit(
            queue(&["a"]),
            EditorExit::BackOut("b".into()),
            SendTarget::Attached,
        );
        let Decision::Keep(kept) = decide(TurnOutcome::Replied, held) else {
            panic!("a backed-out queue must not send");
        };
        assert_eq!(draft_with_queue(None, &kept), Some("a\n\nb".to_string()));
    }

    #[test]
    fn queue_follows_the_restored_draft() {
        assert_eq!(
            draft_with_queue(Some("msg".into()), &entries(&["a", "b"])),
            Some("msg\n\na\n\nb".to_string())
        );
    }

    #[test]
    fn queue_alone_or_draft_alone_is_unchanged() {
        assert_eq!(
            draft_with_queue(None, &entries(&["a"])),
            Some("a".to_string())
        );
        assert_eq!(
            draft_with_queue(Some("msg".into()), &[]),
            Some("msg".to_string())
        );
        assert_eq!(draft_with_queue(None, &[]), None);
    }

    #[test]
    fn exit_notice_counts_entries_and_typed_text() {
        let queue = Queue {
            entries: entries(&["a", " "]),
            held: false,
            typed: "xyz".into(),
            notes: Vec::new(),
        };
        assert_eq!(unsent(&queue), texts(&["a", "xyz"]));
        assert_eq!(exit_notice(0, true), None);
        assert_eq!(
            exit_notice(1, true),
            Some("1 queued message not sent; saved to history.".to_string())
        );
        assert_eq!(
            exit_notice(2, true),
            Some("2 queued messages not sent; saved to history.".to_string())
        );
    }

    #[test]
    fn exit_notice_says_not_all_saved_when_a_save_failed() {
        assert_eq!(exit_notice(0, false), None);
        assert_eq!(
            exit_notice(1, false),
            Some("1 queued message not sent; not all saved to history.".to_string())
        );
        assert_eq!(
            exit_notice(2, false),
            Some("2 queued messages not sent; not all saved to history.".to_string())
        );
    }

    #[test]
    fn typed_text_follows_the_draft_and_is_never_sent() {
        assert_eq!(draft_with_typed(None, ""), None);
        assert_eq!(draft_with_typed(None, "xyz"), Some("xyz".to_string()));
        assert_eq!(
            draft_with_typed(Some("a".into()), "xyz"),
            Some("a\n\nxyz".to_string())
        );
    }

    #[test]
    fn a_denied_turn_sends_the_queue() {
        assert_eq!(
            decide(TurnOutcome::Denied, queue(&["a", "b"])),
            Decision::Send {
                text: "a\n\nb".to_string(),
                rest: Vec::new()
            }
        );
    }

    #[test]
    fn replied_turn_sends_merged_entries() {
        assert_eq!(
            decide(TurnOutcome::Replied, queue(&["a", "b"])),
            Decision::Send {
                text: "a\n\nb".to_string(),
                rest: Vec::new()
            }
        );
    }

    fn batches(items: &[&str]) -> Vec<String> {
        let mut left = entries(items);
        let mut out = Vec::new();
        while let Some((text, rest)) = next_batch(left) {
            out.push(text.line);
            left = rest;
        }
        out
    }

    #[test]
    fn queued_tour_stays_separate() {
        assert_eq!(
            batches(&["first", "/tour worker w1", "last"]),
            texts(&["first", "/tour worker w1", "last"])
        );
    }

    #[test]
    fn double_bang_entry_runs_on_its_own_between_its_neighbours() {
        assert_eq!(
            batches(&["a", "b", "!!ls", "c", " !!pwd", "!!x"]),
            texts(&["a\n\nb", "!!ls", "c", " !!pwd", "!!x"])
        );
        assert_eq!(batches(&["!!ls", "a"]), texts(&["!!ls", "a"]));
        assert_eq!(batches(&["!!", "a"]), texts(&["!!\n\na"]));
        assert_eq!(batches(&["!ls", "a"]), texts(&["!ls", "a"]));
        assert!(batches(&[]).is_empty());
    }

    #[test]
    fn single_bang_entry_runs_on_its_own_between_its_neighbours() {
        assert_eq!(
            batches(&["a", "!ls", "b", "c", " !pwd"]),
            texts(&["a", "!ls", "b\n\nc", " !pwd"])
        );
        assert_eq!(batches(&["a", "!ls"]), texts(&["a", "!ls"]));
        assert_eq!(batches(&["!", "a"]), texts(&["!\n\na"]));
    }

    #[test]
    fn replied_turn_sends_the_first_batch_and_keeps_the_rest_in_order() {
        assert_eq!(
            decide(TurnOutcome::Replied, queue(&["a", "!!ls", "b"])),
            Decision::Send {
                text: "a".to_string(),
                rest: entries(&["!!ls", "b"])
            }
        );
    }

    #[test]
    fn replied_turn_with_empty_queue_keeps_nothing() {
        assert_eq!(
            decide(TurnOutcome::Replied, Queue::default()),
            Decision::Keep(Vec::new())
        );
    }

    #[test]
    fn failed_or_cancelled_turn_keeps_entries() {
        assert_eq!(
            decide(TurnOutcome::Unanswered, queue(&["a"])),
            Decision::Keep(entries(&["a"]))
        );
    }

    #[test]
    fn exit_keeps_entries() {
        assert_eq!(
            decide(TurnOutcome::Exit, queue(&["a"])),
            Decision::Keep(entries(&["a"]))
        );
    }

    #[test]
    fn editor_cancel_after_reply_keeps_entries() {
        let (cancelled, _) = on_exit(queue(&["a"]), EditorExit::Cancelled, SendTarget::Attached);
        assert_eq!(
            decide(TurnOutcome::Replied, cancelled),
            Decision::Keep(entries(&["a"]))
        );
    }

    #[test]
    fn open_waits_alone_between_two_queued_messages() {
        let (first, rest) = next_batch(entries(&["before", "/open ONE-1", "after"])).unwrap();
        assert_eq!(first, Queued::attached("before"));
        let (open, rest) = next_batch(rest).unwrap();
        assert_eq!(open, Queued::attached("/open ONE-1"));
        assert_eq!(rest, entries(&["after"]));
    }

    #[test]
    fn a_switch_line_is_its_own_batch() {
        assert_eq!(
            next_batch(entries(&["/thread side", "hi"])),
            Some((Queued::attached("/thread side"), entries(&["hi"])))
        );
        assert_eq!(
            next_batch(entries(&["hi", "/thread side", "yo"])),
            Some((Queued::attached("hi"), entries(&["/thread side", "yo"])))
        );
        assert_eq!(
            next_batch(entries(&["a", "  /thread main  "])),
            Some((Queued::attached("a"), entries(&["  /thread main  "])))
        );
        assert_eq!(
            next_batch(entries(&["/threads are slow", "b"])),
            Some((Queued::attached("/threads are slow\n\nb"), Vec::new()))
        );
        assert_eq!(
            next_batch(entries(&["/merge requests failing on CI", "b"])),
            Some((
                Queued::attached("/merge requests failing on CI\n\nb"),
                Vec::new()
            ))
        );
        assert_eq!(
            next_batch(entries(&["fix", "/thread merge a", "run it"])),
            Some((
                Queued::attached("fix"),
                entries(&["/thread merge a", "run it"])
            ))
        );
        assert_eq!(
            next_batch(entries(&["/thread merge a", "run it"])),
            Some((Queued::attached("/thread merge a"), entries(&["run it"])))
        );
    }

    #[test]
    fn leaving_saves_the_queue_and_the_typed_text() {
        let mut queue = queue(&["a", " "]);
        queue.typed = "b".to_string();
        assert_eq!(unsent(&queue), texts(&["a", "b"]));
        assert_eq!(
            unsent_texts(&entries(&["c"]), "draft in the editor"),
            texts(&["c", "draft in the editor"])
        );
        assert_eq!(unsent_texts(&[], "  \n"), Vec::<String>::new());
    }

    fn routed(line: &str) -> Route {
        route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new())
    }

    #[test]
    fn mid_turn_thread_ops_and_usage_errors_run_at_once() {
        for line in [
            "/thread ls",
            "/thread pull auth",
            "/thread drop auth",
            "/thread open",
        ] {
            assert!(matches!(at_once(routed(line)), MidTurn::Run(_)), "{line}");
        }
    }

    #[test]
    fn a_mid_turn_switch_is_checked_then_queued() {
        for line in ["/thread switch side", "/thread main"] {
            assert!(matches!(at_once(routed(line)), MidTurn::Check(_)), "{line}");
        }
    }

    #[test]
    fn merge_and_plain_text_wait_in_the_queue() {
        for line in ["/thread merge auth", "fix the test"] {
            assert!(matches!(at_once(routed(line)), MidTurn::Queue), "{line}");
        }
    }

    #[test]
    fn a_refused_switch_is_swallowed_and_an_allowed_one_stays_queued() {
        let refused = switch_verdict(Err("main is in use".to_string()));
        assert_eq!(refused, Verdict::Refused("main is in use".to_string()));
        assert!(!refused.keeps_line());
        let queued = switch_verdict(Ok(()));
        assert_eq!(queued, Verdict::Queued);
        assert!(queued.keeps_line());
        assert_eq!(queued.notice(), QUEUED_SWITCH_NOTICE);
    }

    #[test]
    fn notes_leave_the_queue_whatever_the_turn_did() {
        let mut noted = queue(&["a"]);
        noted.notes = texts(&["/thread park x\n\nparked"]);
        let (notes, rest) = take_notes(noted);
        assert_eq!(notes, texts(&["/thread park x\n\nparked"]));
        assert_eq!(rest, queue(&["a"]));
        for outcome in [
            TurnOutcome::Replied,
            TurnOutcome::Unanswered,
            TurnOutcome::Exit,
        ] {
            let mut noted = queue(&[]);
            noted.notes = texts(&["row"]);
            let (notes, rest) = take_notes(noted);
            assert_eq!(notes, texts(&["row"]), "{outcome:?}");
            assert_eq!(
                decide(outcome, rest),
                Decision::Keep(Vec::new()),
                "{outcome:?}"
            );
        }
    }

    #[test]
    fn a_line_refused_mid_turn_becomes_the_next_draft() {
        let refused = with_fix(queue(&["a"]), &routed("/threads ls"));
        assert_eq!(refused.typed, "/thread ls");
        assert_eq!(refused.entries, entries(&["a"]));
        assert_eq!(
            with_fix(queue(&["a"]), &routed("/thread ls")),
            queue(&["a"])
        );
    }

    #[test]
    fn a_local_surf_during_a_turn_is_checked_like_a_switch() {
        use ralph_core::chat_surf::Place;

        let surf = routed("/thread surf");
        assert!(matches!(
            at_once(surf.clone().retraced(Some(&Place::Main))),
            MidTurn::Check(_)
        ));
        assert!(matches!(at_once(surf.retraced(None)), MidTurn::Run(_)));
    }
}

#[cfg(test)]
mod web_queue_tests {
    use super::{next_batch, Queued};

    #[test]
    fn queued_web_preserves_both_messages() {
        let entries = ["before", "/web", "after"].map(Queued::attached).to_vec();
        let (first, rest) = next_batch(entries).unwrap();
        assert_eq!(first, Queued::attached("before"));
        let (web, rest) = next_batch(rest).unwrap();
        assert_eq!(web, Queued::attached("/web"));
        assert_eq!(rest, [Queued::attached("after")]);
    }
}
