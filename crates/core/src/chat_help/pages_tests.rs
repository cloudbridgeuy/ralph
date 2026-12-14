use super::*;
use crate::chat_hold::HoldFilter;
use crate::chat_mute::{MuteMarker, MuteScope};
use crate::chat_process::SessionCost;
use crate::chat_status::{ScheduleState, Status, WatchState, WorkerActivity, WorkerState};
use crate::status_queue::QueueCell;
use crate::status_segments::{segments, Context};
use crate::workers_view::RowState;

fn every_field_status() -> Status {
    Status {
        unread: 2,
        workers: vec![WorkerState {
            id: "w1".into(),
            state: RowState::Live(WorkerActivity::Running),
        }],
        watches: vec![WatchState {
            id: "watch:w1".into(),
            left: None,
        }],
        schedule: vec![ScheduleState {
            id: "nightly".into(),
            time: "23:00".into(),
        }],
        process: Some(ProcessCell {
            cost: Some(SessionCost {
                total: 4.12,
                delta: Some(0.31),
                missing: false,
            }),
            ..EXAMPLE_PROCESS
        }),
        queue: Some(QueueCell {
            running: true,
            count: 1,
            held: false,
        }),
        hold: Some(HoldFilter::Any),
        stage: 1,
        ..Status::default()
    }
}

#[test]
fn help_status_lists_fields_in_the_order_the_bar_draws_them() {
    let context = Context {
        name: "ralph".into(),
        thread: Some("spike".into()),
        alias: Some("haiku".into()),
        resolved: None,
        mute: Some(MuteMarker {
            scope: MuteScope::All,
            until: None,
        }),
    };
    let drawn: Vec<&str> = segments(&every_field_status(), &context)
        .iter()
        .map(|segment| segment_help(segment.kind).0)
        .collect();
    let listed: Vec<&str> = SEGMENTS.iter().map(|kind| segment_help(*kind).0).collect();
    assert_eq!(listed, drawn);
}

#[test]
fn help_keys_names_the_keys_that_leave_a_hold() {
    let text = help_topic(Some("keys")).unwrap_or_default();
    assert!(
        text.contains("\nKeys during /hold\n  Ctrl-Q, Ctrl-D, Ctrl-C  "),
        "{text}"
    );
}

const KEYS_PAGE: &str = include_str!("../../../../docs/keys.md");
const STATUS_BAR_PAGE: &str = include_str!("../../../../docs/status-bar.md");
const SUMMARY: &str = include_str!("../../../../docs/SUMMARY.md");
const CHAT_SPEC: &str = include_str!("../../../../docs/contributing/ralph-chat.md");

fn rows_missing(page: &str, labels: &[&str]) -> Vec<String> {
    labels
        .iter()
        .map(|label| label.replace('<', "\\<"))
        .filter(|label| !page.contains(&format!("\n| {label} |")))
        .collect()
}

#[test]
fn keys_page_lists_every_key_that_help_keys_shows() {
    let labels: Vec<&str> = [PROMPT_KEYS, VI_KEYS, TURN_KEYS, QUEUE_KEYS, HOLD_KEYS]
        .into_iter()
        .flatten()
        .map(|key| key.keys)
        .collect();
    assert_eq!(rows_missing(KEYS_PAGE, &labels), Vec::<String>::new());
}

#[test]
fn status_bar_page_lists_every_field_and_mode_of_help_status() {
    let labels: Vec<&str> = SEGMENTS
        .iter()
        .map(|kind| segment_help(*kind).0)
        .chain(MODES.iter().map(|mode| mode.label()))
        .collect();
    assert_eq!(rows_missing(STATUS_BAR_PAGE, &labels), Vec::<String>::new());
}

#[test]
fn summary_lists_the_keys_and_status_bar_pages() {
    let missing: Vec<&str> = ["(keys.md)", "(status-bar.md)"]
        .into_iter()
        .filter(|link| !SUMMARY.contains(link))
        .collect();
    assert_eq!(missing, Vec::<&str>::new());
}

#[test]
fn keys_page_matches_the_help_tables() {
    assert_eq!(KEYS_PAGE, keys_page_text());
}

#[test]
fn status_bar_page_matches_the_help_tables() {
    assert_eq!(STATUS_BAR_PAGE, status_bar_page_text());
}

#[test]
fn keys_page_explains_tab_and_path_completion() {
    let missing: Vec<&str> = ["\n## Tab completion\n", "\n## Path completion\n"]
        .into_iter()
        .filter(|heading| !KEYS_PAGE.contains(heading))
        .collect();
    assert_eq!(missing, Vec::<&str>::new());
}

#[test]
fn chat_spec_keeps_no_copy_of_the_tab_completion_table() {
    let copies: Vec<&str> = [
        "| After | Tab offers |",
        "Tab on a word starting with",
        "Tab after `/hold `",
        "Tab after `/nudge `",
    ]
    .into_iter()
    .filter(|fact| CHAT_SPEC.contains(fact))
    .collect();
    assert_eq!(copies, Vec::<&str>::new());
}

#[test]
fn chat_spec_leaves_the_key_list_to_the_keys_page() {
    let copies: Vec<&str> = [
        "Alt-Enter or Ctrl-J inserts a newline",
        "Esc Esc clears the whole draft",
        "Ctrl-D or Ctrl-C at the prompt quits",
        "The insert keymap keeps",
    ]
    .into_iter()
    .filter(|fact| CHAT_SPEC.contains(fact))
    .collect();
    assert_eq!(copies, Vec::<&str>::new());
}

#[test]
fn status_bar_page_explains_terminal_status_and_title() {
    let missing: Vec<&str> = ["\n## Terminal status\n", "\n## Terminal title\n"]
        .into_iter()
        .filter(|heading| !STATUS_BAR_PAGE.contains(heading))
        .collect();
    assert_eq!(missing, Vec::<&str>::new());
}

#[test]
fn chat_spec_terminal_sections_link_to_the_status_bar_page() {
    let missing: Vec<&str> = [
        "(../status-bar.md#terminal-status)",
        "(../status-bar.md#terminal-title)",
    ]
    .into_iter()
    .filter(|link| !CHAT_SPEC.contains(link))
    .collect();
    assert_eq!(missing, Vec::<&str>::new());
}

#[test]
fn chat_spec_leaves_the_status_fields_to_the_status_bar_page() {
    let copies: Vec<&str> = [
        "`T` is the turn count on the live claude process",
        "On the first turn after a reset the two long forms",
        "first match wins: `NAP`",
        "| `/hold` is active |",
    ]
    .into_iter()
    .filter(|fact| CHAT_SPEC.contains(fact))
    .collect();
    assert_eq!(copies, Vec::<&str>::new());
}

const WORKERS_GUIDE: &str = include_str!("../../../../docs/guide/workers.md");

fn mute_help() -> String {
    help_topic(Some("mute"))
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn mute_help_names_the_shared_file_and_the_cli() {
    let help = mute_help();
    let missing: Vec<&str> = [
        "mute.json",
        "ralph mute",
        "threads",
        "--connect",
        "next poll",
    ]
    .into_iter()
    .filter(|fact| !help.contains(fact))
    .collect();
    assert_eq!(missing, Vec::<&str>::new());
}

#[test]
fn mute_help_no_longer_says_this_chat() {
    assert!(!mute_help().contains("in this chat"));
}

#[test]
fn status_legend_names_ralph_mute() {
    assert!(segment_help(Kind::Mute).1.contains("ralph mute"));
}

#[test]
fn workers_guide_explains_mute_precedence() {
    let missing: Vec<&str> = ["`ralph mute`", "`mute.json`", "next poll", "stays off"]
        .into_iter()
        .filter(|fact| !WORKERS_GUIDE.contains(fact))
        .collect();
    assert_eq!(missing, Vec::<&str>::new());
}

#[test]
fn help_topic_serve_covers_cli_and_guide() {
    let overview = overview_text(80);
    assert!(overview.contains("serve"), "{overview}");
    let tool = help_tool();
    let description = tool["description"].as_str().unwrap_or_default();
    assert!(description.contains("`serve`"), "{description}");
    let text = help_topic(Some("serve")).unwrap();
    for want in [
        "ralph serve --store",
        "--print-socket",
        "ralph chat --connect",
        "Ctrl-D",
        "/web",
        "ralph-serve.html",
    ] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }
}
