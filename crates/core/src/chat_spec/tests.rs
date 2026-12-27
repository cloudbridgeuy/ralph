use super::*;
use crate::chat_help::Command;
use crate::chat_status::{WorkerActivity, WorkerState};
use crate::chat_thread::ThreadId;
use crate::chat_thread_cmd::{parse_thread_args, ThreadLine};
use crate::workers_view::RowState;

fn texts(found: Option<SpecCompletion>) -> Vec<String> {
    found.map_or_else(Vec::new, |found| {
        found.values.into_iter().map(|value| value.text).collect()
    })
}

#[test]
fn a_slash_offers_every_command_name_with_a_space() {
    let found = spec_completions("/", 1, &CompletionFacts::default());
    assert_eq!(texts(found.clone()).len(), Command::ALL.len());
    assert!(found.is_some_and(|found| found.values.iter().all(|value| value.append_space)));
}

#[test]
fn a_partial_command_name_is_replaced_from_its_slash() {
    let found = spec_completions("  /th", 5, &CompletionFacts::default());
    assert_eq!(found.as_ref().map(|found| found.span.clone()), Some(2..5));
    assert_eq!(texts(found), ["/thread"]);
}

#[test]
fn no_space_is_added_before_existing_whitespace() {
    let found = spec_completions("/th x", 3, &CompletionFacts::default());
    assert_eq!(
        found.map(|found| found.values),
        Some(vec![SpecValue {
            text: "/thread".to_string(),
            append_space: false,
        }])
    );
}

#[test]
fn paths_and_prose_are_left_to_other_completers() {
    for line in ["/Us", "/Users/", "/thread/x", "see /th", "th", ""] {
        let found = spec_completions(line, line.len(), &CompletionFacts::default());
        assert_eq!(found, None, "{line}");
    }
}

fn worker(id: &str, state: RowState) -> WorkerState {
    WorkerState {
        id: id.to_string(),
        state,
    }
}

fn complete(line: &str, current: Option<&str>) -> Option<Vec<String>> {
    let current = current.map(|name| ThreadId::parse(name).unwrap());
    let threads = ["auth", "side", "sub"].map(String::from);
    let workers = ["w1", "w2"].map(|id| worker(id, RowState::Live(WorkerActivity::Idle)));
    let facts = CompletionFacts {
        current: current.as_ref(),
        threads: &threads,
        workers: &workers,
        tours: &[],
        tour_workers: &[],
        inbox_positions: &crate::inbox::inbox_positions(2),
    };
    let found = spec_completions(line, line.len(), &facts);
    found.map(|found| texts(Some(found)))
}

fn words(list: &[&str]) -> Option<Vec<String>> {
    Some(list.iter().map(ToString::to_string).collect())
}

#[test]
fn switch_completion_lists_open_threads_without_the_current_one() {
    assert_eq!(
        complete("/thread switch ", Some("side")),
        words(&["auth", "sub"])
    );
    assert_eq!(complete("/thread switch s", None), words(&["side", "sub"]));
}

#[test]
fn subcommand_completion_offers_main_only_inside_a_thread() {
    let inside = [
        "close", "drop", "ls", "main", "merge", "open", "park", "pull", "revive", "surf", "switch",
    ];
    assert_eq!(complete("/thread ", Some("side")), words(&inside));
    assert_eq!(
        complete("/thread m", Some("side")),
        words(&["main", "merge"])
    );
    assert_eq!(complete("/thread m", None), words(&["merge"]));
}

#[test]
fn close_is_offered_only_inside_a_thread() {
    assert_eq!(complete("/thread c", Some("side")), words(&["close"]));
    assert_eq!(complete("/thread c", None), None);
}

#[test]
fn close_offers_merge_and_drop() {
    let both = words(&["--drop", "--merge"]);
    assert_eq!(complete("/thread close ", Some("side")), both);
    assert_eq!(complete("/thread close --", Some("side")), both);
    assert_eq!(complete("/thread close --merge ", Some("side")), None);
    assert_eq!(complete("/thread close ", None), None);
}

#[test]
fn completion_stops_after_the_name_and_where_nothing_is_offered() {
    for line in [
        "/thread switch auth ",
        "/thread park ",
        "/thread open ",
        "/thread revive ",
        "/main ",
    ] {
        assert_eq!(complete(line, Some("side")), None, "{line}");
    }
}

#[test]
fn subcommands_take_a_space_and_thread_names_do_not() {
    let spaced = |line: &str| {
        let threads = ["auth".to_string()];
        let facts = CompletionFacts {
            threads: &threads,
            ..CompletionFacts::default()
        };
        spec_completions(line, line.len(), &facts)
            .map(|found| (found.span, found.values[0].append_space))
    };
    assert_eq!(spaced("/thread sw"), Some((8..10, true)));
    assert_eq!(spaced("/thread switch au"), Some((15..17, false)));
}

#[test]
fn open_offers_flags_once_a_name_or_a_dash_is_typed() {
    let all = ["--auto-drop", "--auto-merge", "--model", "--new"];
    for line in ["/thread open x ", "/thread open x --", "/thread open --"] {
        assert_eq!(complete(line, None), words(&all), "{line}");
    }
}

#[test]
fn used_and_exclusive_open_flags_are_not_offered() {
    assert_eq!(
        complete("/thread open x --auto-merge --", None),
        words(&["--model", "--new"])
    );
    assert_eq!(
        complete("/thread open x --model opus --", None),
        words(&["--auto-drop", "--auto-merge", "--new"])
    );
    for line in ["/thread open x y --", "/thread open x --nope --"] {
        assert_eq!(complete(line, None), None, "{line}");
    }
}

#[test]
fn model_values_are_the_aliases() {
    assert_eq!(
        complete("/thread open opus --model ", None),
        words(&["haiku", "opus", "sonnet"])
    );
}

#[test]
fn merge_pull_park_and_drop_name_open_threads_only_in_main() {
    let all = ["auth", "side", "sub"];
    for sub in ["pull", "park", "drop", "merge"] {
        let line = format!("/thread {sub} ");
        assert_eq!(complete(&line, None), words(&all), "{line}");
        assert_eq!(complete(&line, Some("side")), None, "{line}");
    }
    assert_eq!(complete("/thread drop auth ", None), None);
}

#[test]
fn merge_offers_view_once() {
    for line in ["/thread merge auth ", "/thread merge --v"] {
        assert_eq!(complete(line, None), words(&["--view"]), "{line}");
    }
    for line in [
        "/thread merge auth --view ",
        "/thread merge --rebase auth --",
    ] {
        assert_eq!(complete(line, None), None, "{line}");
    }
}

#[test]
fn ls_offers_merged_once() {
    for line in ["/thread ls ", "/thread ls --", "/thread ls --m"] {
        assert_eq!(complete(line, None), words(&["--merged"]), "{line}");
        assert_eq!(complete(line, Some("side")), words(&["--merged"]), "{line}");
    }
    assert_eq!(complete("/thread ls --merged ", None), None);
}

#[test]
fn every_offered_flag_is_accepted_by_the_parser() {
    for line in [
        "/thread ls ",
        "/thread open x ",
        "/thread open x --auto-drop ",
        "/thread open x --model opus ",
        "/thread merge x ",
        "/thread close ",
    ] {
        let offered = complete(line, Some("side")).unwrap_or_default();
        assert!(!offered.is_empty(), "{line}");
        for flag in offered {
            let value = if flag == "--model" { " opus" } else { "" };
            let typed = format!("{line}{flag}{value}");
            let args = typed.strip_prefix("/thread").unwrap();
            assert!(
                matches!(
                    parse_thread_args(args),
                    ThreadLine::Op(Ok(_)) | ThreadLine::Close(Ok(_))
                ),
                "{typed}"
            );
        }
    }
}

#[test]
fn command_words_are_offered_in_the_first_position() {
    let cases: [(&str, &[&str]); 7] = [
        ("/inbox ", &["drop", "list", "next", "peek"]),
        ("/watch ", &["list", "start", "stop"]),
        ("/watch start ", &["--persistent"]),
        ("/schedule ", &["cancel", "list"]),
        ("/stage ", &["add", "done", "edit", "raw"]),
        ("/stage add ", &["decision", "followup", "owed"]),
        (
            "/send-it ",
            &["edit", "go", "off", "save", "status", "templates"],
        ),
    ];
    for (line, offered) in cases {
        assert_eq!(complete(line, None), words(offered), "{line}");
    }
}

#[test]
fn ids_and_free_text_are_not_completed() {
    for line in [
        "/inbox peek ",
        "/watch stop ",
        "/watch start make ",
        "/schedule cancel ",
        "/stage done ",
        "/stage raw ",
        "/send-it fix the ",
    ] {
        assert_eq!(complete(line, None), None, "{line}");
    }
}

#[test]
fn diff_offers_its_words_then_worker_ids_then_windows() {
    assert_eq!(
        complete("/diff ", None),
        words(&["ago", "last", "now", "worker"])
    );
    assert_eq!(complete("/diff worker ", None), words(&["w1", "w2"]));
    assert_eq!(complete("/diff worker w1 ", None), words(&["ago", "last"]));
    for line in ["/diff now ", "/diff worker last ", "/diff ./sr"] {
        assert_eq!(complete(line, None), None, "{line}");
    }
}

#[test]
fn workers_offers_ids_and_the_costs_words() {
    let views_and_windows = ["7d", "all", "harness", "model", "role", "ticket", "today"];
    assert_eq!(complete("/workers ", None), words(&["costs", "w1", "w2"]));
    assert_eq!(complete("/workers costs ", None), words(&views_and_windows));
    assert_eq!(
        complete("/workers costs role ", None),
        words(&["7d", "all", "today"])
    );
    assert_eq!(complete("/workers costs today ", None), None);
    assert_eq!(complete("/workers w1 ", None), None);
}

#[test]
fn answer_completes_only_the_worker() {
    assert_eq!(complete("/answer w", None), words(&["w1", "w2"]));
    assert_eq!(complete("/answer w1 ", None), None);
}

#[test]
fn answer_and_open_leave_out_gone_and_unparsed_workers() {
    let live = RowState::Live(WorkerActivity::Running);
    let workers = [
        worker("bad_id", live),
        worker("gone", RowState::Gone),
        worker("w1", live),
    ];
    let facts = CompletionFacts {
        workers: &workers,
        ..CompletionFacts::default()
    };
    let offered = |line: &str| texts(spec_completions(line, line.len(), &facts));
    assert_eq!(offered("/answer "), ["w1"]);
    assert_eq!(offered("/hold "), [""; 0]);
    assert_eq!(offered("/diff worker "), ["bad_id", "gone", "w1"]);
    assert_eq!(offered("/workers "), ["bad_id", "costs", "gone", "w1"]);
}

#[test]
fn read_offers_modes_and_the_cursor_flag_after_an_id() {
    assert_eq!(
        complete("/read 4-9 ", None),
        words(&["--cursor", "raw", "summary"])
    );
    assert_eq!(complete("/read 4-9 raw ", None), words(&["--cursor"]));
    for line in ["/read ", "/read --", "/read 4 --cursor ", "/read 4 raw x "] {
        assert_eq!(complete(line, None), None, "{line}");
    }
}

#[test]
fn search_and_rules_offer_the_cursor_flag_where_it_parses() {
    for line in ["/search retry ", "/search a b --", "/rules ", "/rules --c"] {
        assert_eq!(complete(line, None), words(&["--cursor"]), "{line}");
    }
    for line in [
        "/search ",
        "/search a --cursor c ",
        "/rules x ",
        "/recall a ",
    ] {
        assert_eq!(complete(line, None), None, "{line}");
    }
}

#[test]
fn completion_quotes_a_spaced_name() {
    use crate::chat_thread::{RowState, ThreadLabel};
    use crate::chat_thread_id::ThreadRow;
    let rows = [ThreadRow {
        id: ThreadId::parse("t1").unwrap(),
        label: ThreadLabel::parse("auth fix").unwrap(),
        state: RowState::Open,
    }];
    assert_eq!(thread_completion_names(&rows, None), vec!["\"auth fix\""]);
}

#[test]
fn completion_offers_ids_for_duplicate_names() {
    use crate::chat_thread::{RowState, ThreadLabel};
    use crate::chat_thread_id::ThreadRow;
    let rows = [
        ThreadRow {
            id: ThreadId::parse("t1").unwrap(),
            label: ThreadLabel::parse("auth fix").unwrap(),
            state: RowState::Open,
        },
        ThreadRow {
            id: ThreadId::parse("t2").unwrap(),
            label: ThreadLabel::parse("auth fix").unwrap(),
            state: RowState::Open,
        },
    ];
    assert_eq!(thread_completion_names(&rows, None), vec!["t1", "t2"]);
}

#[test]
fn tab_after_help_offers_the_topics() {
    let found = texts(spec_completions("/help ", 6, &CompletionFacts::default()));
    for topic in [
        "diff", "thread", "keys", "cells", "status", "images", "config",
    ] {
        assert!(found.iter().any(|text| text == topic), "{topic}: {found:?}");
    }
}

#[test]
fn web_help_and_completion_agree() {
    let found = texts(spec_completions("/web ", 5, &CompletionFacts::default()));
    for word in ["--tailscale", "--lan", "stop"] {
        assert!(found.contains(&word.to_string()), "missing {word}");
    }
    assert!(crate::chat_help::help_topic(Some("web")).is_ok());
}

#[test]
fn drop_all_is_offered_and_documented() {
    let line = "/inbox drop --a";
    assert_eq!(
        texts(spec_completions(
            line,
            line.len(),
            &CompletionFacts::default()
        )),
        ["--all"]
    );
    assert!(crate::chat_help::help_topic(Some("inbox"))
        .unwrap()
        .contains("/inbox drop --all"));
}

#[test]
fn inbox_drop_completion_tracks_positions_and_prefixes() {
    let empty = |line: &str| {
        texts(spec_completions(
            line,
            line.len(),
            &CompletionFacts::default(),
        ))
    };
    assert_eq!(empty("/inbox drop "), ["--all"]);
    assert_eq!(empty("/inbox drop --a"), ["--all"]);
    assert!(empty("/inbox drop 1 ").is_empty());
    assert!(empty("/inbox drop --all ").is_empty());
    assert_eq!(complete("/inbox drop ", None), words(&["--all", "1", "2"]));
    assert_eq!(complete("/inbox drop 2", None), words(&["2"]));
    assert_eq!(complete("/inbox drop --a", None), words(&["--all"]));
}

#[test]
fn tab_expands_op_to_open_with_one_space() {
    for (line, cursor, span, spaced) in [("  /op", 5, 2..5, true), ("/op x", 3, 0..3, false)] {
        let found = spec_completions(line, cursor, &CompletionFacts::default()).unwrap();
        assert_eq!(found.span, span);
        assert_eq!(texts(Some(found.clone())), ["/open"]);
        assert_eq!(found.values[0].append_space, spaced);
    }
}

#[test]
fn open_offers_ids_without_subcommands_or_flags() {
    assert_eq!(complete("/open ", None), words(&["w1", "w2"]));
    for line in [
        "/open --",
        "/open --store",
        "/open --thread",
        "/open --changed",
        "/open --profile",
    ] {
        assert_eq!(complete(line, None), None, "{line}");
    }
}

#[test]
fn open_filters_the_live_worker_prefix_in_this_thread() {
    let live = RowState::Live(WorkerActivity::Idle);
    let workers = [
        worker("GUZ-1", live),
        worker("GUZ-2", live),
        worker("GUZ-1_bad", live),
        worker("GUZ-19", RowState::Gone),
    ];
    let facts = CompletionFacts {
        workers: &workers,
        ..CompletionFacts::default()
    };
    let found = spec_completions("/open GUZ-1", 11, &facts).unwrap();
    assert_eq!(found.span, 6..11);
    assert!(!found.values[0].append_space);
    assert_eq!(texts(Some(found)), ["GUZ-1"]);
    let other = [worker("GUZ-12", live)];
    let facts = CompletionFacts {
        workers: &other,
        ..CompletionFacts::default()
    };
    assert_eq!(
        texts(spec_completions("/open GUZ-1", 11, &facts)),
        ["GUZ-12"]
    );
}

#[test]
fn open_stops_after_one_worker() {
    for line in ["/open w1 ", "/open w1 --", "/open w1 w"] {
        assert_eq!(complete(line, None), None, "{line}");
    }
}

#[test]
fn tour_command_completes_from_prefix() {
    assert_eq!(complete("/to", None), words(&["/tour"]));
}

#[test]
fn tab_offers_all_tour_verbs() {
    assert_eq!(
        complete("/tour ", None),
        words(&["delete", "list", "open", "search", "worker"])
    );
    for word in ["delete", "list", "open", "search", "worker"] {
        assert_eq!(
            complete(&format!("/tour {}", &word[..1]), None),
            words(&[word])
        );
    }
}

#[test]
fn tour_completes_only_worker_ids() {
    let live = RowState::Live(WorkerActivity::Running);
    let workers = [
        worker("w1", live),
        worker("w2", RowState::Live(WorkerActivity::Idle)),
        worker("w3", RowState::Gone),
        worker("bad_id", live),
    ];
    let facts = CompletionFacts {
        workers: &workers,
        ..CompletionFacts::default()
    };
    assert_eq!(
        texts(spec_completions("/tour worker w", 14, &facts)),
        ["w1", "w2"]
    );
}

#[test]
fn tour_completion_stops_after_worker_and_never_offers_flags() {
    let workers = [worker("w1", RowState::Live(WorkerActivity::Idle))];
    let facts = CompletionFacts {
        workers: &workers,
        ..CompletionFacts::default()
    };
    let line = "/tour worker w";
    assert_eq!(
        spec_completions(line, line.len(), &facts).map(|found| found.values),
        Some(vec![SpecValue {
            text: "w1".to_string(),
            append_space: false,
        }])
    );
    for line in ["/tour worker w1 ", "/tour --", "/tour worker --"] {
        assert_eq!(complete(line, None), None, "{line}");
    }
}
