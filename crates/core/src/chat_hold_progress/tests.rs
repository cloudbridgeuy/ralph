use super::*;
use crate::ansi::{DIM, RESET};
use crate::chat_hold::redraw as hold_redraw;
use crate::worker::{ChildState, HarnessId, WorkerId};

fn full() -> HoldProgress {
    HoldProgress {
        id: WorkerId::parse("GUZ-1162").unwrap(),
        harness: HarnessId::Codex,
        model: crate::worker::parse_display_model("openai/gpt-6"),
        activity: Some(ActivityState::Running),
        rebase: Some((9, 15)),
        commits: Some(3),
    }
}

const FULL_LINE: &str = "GUZ-1162 · held 14m · busy · rebase 9/15 · 3 commits";

#[test]
fn wide_line_includes_model() {
    assert_eq!(
        line(&full(), 845, 120, false),
        format!("{FULL_LINE} · codex · openai/gpt-6")
    );
}

#[test]
fn elapsed_uses_seconds_minutes_and_hours() {
    let at = |secs| {
        line(
            &HoldProgress {
                activity: None,
                rebase: None,
                commits: None,
                ..full()
            },
            secs,
            80,
            false,
        )
    };
    assert_eq!(at(45), "GUZ-1162 · held 45s · codex · openai/gpt-6");
    assert_eq!(at(14 * 60), "GUZ-1162 · held 14m · codex · openai/gpt-6");
    assert_eq!(
        at(3600 + 5 * 60),
        "GUZ-1162 · held 1h05m · codex · openai/gpt-6"
    );
}

#[test]
fn activity_words_map_and_none_is_omitted() {
    let with = |activity| {
        line(
            &HoldProgress {
                activity,
                rebase: None,
                commits: None,
                ..full()
            },
            845,
            80,
            false,
        )
    };
    assert_eq!(
        with(Some(ActivityState::Running)),
        "GUZ-1162 · held 14m · busy · codex · openai/gpt-6"
    );
    assert_eq!(
        with(Some(ActivityState::Background)),
        "GUZ-1162 · held 14m · busy · codex · openai/gpt-6"
    );
    assert_eq!(
        with(Some(ActivityState::Idle)),
        "GUZ-1162 · held 14m · idle · codex · openai/gpt-6"
    );
    assert_eq!(
        with(Some(ActivityState::Failed)),
        "GUZ-1162 · held 14m · failed · codex · openai/gpt-6"
    );
    assert_eq!(with(None), "GUZ-1162 · held 14m · codex · openai/gpt-6");
}

#[test]
fn one_commit_is_singular() {
    let one = HoldProgress {
        commits: Some(1),
        rebase: None,
        ..full()
    };
    assert_eq!(
        line(&one, 845, 80, false),
        "GUZ-1162 · held 14m · busy · 1 commit · codex · openai/gpt-6"
    );
}

#[test]
fn narrow_widths_drop_segments_right_to_left() {
    let no_commits = "GUZ-1162 · held 14m · busy · rebase 9/15";
    let with_harness = format!("{FULL_LINE} · codex");
    let with_model = format!("{with_harness} · openai/gpt-6");
    let width = unicode_width::UnicodeWidthStr::width(with_model.as_str());
    assert_eq!(line(&full(), 845, width, false), with_model);
    assert_eq!(line(&full(), 845, width - 1, false), with_harness);
    let width = unicode_width::UnicodeWidthStr::width(with_harness.as_str());
    assert_eq!(line(&full(), 845, width - 1, false), FULL_LINE);
    let cases = [
        (53, FULL_LINE),
        (52, FULL_LINE),
        (51, no_commits),
        (40, no_commits),
        (39, "GUZ-1162 · held 14m · busy"),
        (26, "GUZ-1162 · held 14m · busy"),
        (25, "GUZ-1162 · held 14m"),
        (19, "GUZ-1162 · held 14m"),
        (18, "GUZ-1162"),
        (8, "GUZ-1162"),
    ];
    for (width, expected) in cases {
        let shown = line(&full(), 845, width, false);
        assert_eq!(shown, expected, "width {width}");
    }
}

#[test]
fn the_id_truncates_with_an_ellipsis_only_when_it_cannot_fit() {
    assert_eq!(line(&full(), 845, 5, false), "GUZ-…");
    assert_eq!(line(&full(), 845, 1, false), "…");
    assert_eq!(line(&full(), 845, 0, false), "");
}

#[test]
fn width_counts_display_columns() {
    let wide = HoldProgress {
        model: crate::worker::parse_display_model("漢字漢字"),
        ..full()
    };
    let text = "GUZ-1162 · held 14m · busy · rebase 9/15 · 3 commits · codex · 漢字漢字";
    let width = unicode_width::UnicodeWidthStr::width(text);
    assert_eq!(line(&wide, 845, width, false), text);
    assert_eq!(
        line(&wide, 845, width - 1, false),
        format!("{FULL_LINE} · codex")
    );
}

#[test]
fn color_off_is_plain_and_color_on_is_dim() {
    assert!(!line(&full(), 845, 120, false).contains('\x1b'));
    assert_eq!(
        line(&full(), 845, 120, true),
        format!("{DIM}{FULL_LINE} · codex · openai/gpt-6{RESET}")
    );
}

#[test]
fn rebase_progress_parses_trimmed_numbers() {
    assert_eq!(rebase_progress("9\n", " 15\n"), Some((9, 15)));
    assert_eq!(rebase_progress("x", "15"), None);
    assert_eq!(rebase_progress("9", ""), None);
    assert_eq!(rebase_progress("9", "0"), None);
}

#[test]
fn lines_cap_at_three_then_count_the_rest() {
    let many: Vec<HoldProgress> = (0..5)
        .map(|n| HoldProgress {
            id: WorkerId::parse(&format!("W{n}")).unwrap(),
            model: None,
            activity: None,
            rebase: None,
            commits: None,
            ..full()
        })
        .collect();
    assert_eq!(
        lines(&many, 845, 80, false),
        [
            "W0 · held 14m · codex",
            "W1 · held 14m · codex",
            "W2 · held 14m · codex",
            "+2 more"
        ]
    );
    assert_eq!(lines(&many[..3], 845, 80, false).len(), 3);
    assert!(lines(&[], 845, 80, false).is_empty());
    assert_eq!(
        lines(&many, 845, 80, true).last().unwrap(),
        &format!("{DIM}+2 more{RESET}")
    );
}

#[test]
fn redraw_climbs_over_the_old_lines_then_the_bar_rows() {
    let shown = lines_of(&["a", "b"]);
    assert_eq!(redraw(&shown, 0, "BAR\n", 10, 80), "\r\x1b[Ja\nb\nBAR");
    assert_eq!(
        redraw(&shown, 2, "BAR\n", 100, 80),
        "\x1b[2A\r\x1b[1A\x1b[Ja\nb\nBAR"
    );
    assert_eq!(redraw(&[], 2, "BAR", 10, 80), "\x1b[2A\r\x1b[JBAR");
    assert_eq!(redraw(&[], 0, "BAR", 10, 80), hold_redraw("BAR", 10, 80));
}

fn lines_of(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_string()).collect()
}

#[test]
fn hold_state_holds_the_live_workers_the_filter_names() {
    let exited = RunningWorker {
        child: ChildState::Exited,
        ..RunningWorker::headless(WorkerId::parse("gone").unwrap(), HarnessId::Claude)
    };
    let mut running = vec![exited];
    running.extend(
        ["A", "B", "sched-t1"]
            .map(|id| RunningWorker::headless(WorkerId::parse(id).unwrap(), HarnessId::Claude)),
    );
    let ids = |filter: HoldFilter| match hold_state(&filter, &running) {
        HoldState::Clear => Vec::new(),
        HoldState::Holding(held) => held.iter().map(|worker| worker.id.to_string()).collect(),
    };
    assert_eq!(ids(HoldFilter::Any), ["A", "B", "sched-t1"]);
    assert_eq!(ids(HoldFilter::Source("B".to_string())), ["B"]);
    assert_eq!(
        ids(HoldFilter::Set(vec!["B".to_string(), "A".to_string()])),
        ["A", "B"]
    );
    assert_eq!(
        ids(HoldFilter::Source("schedule:t1".to_string())),
        ["sched-t1"]
    );
    for source in ["gone", "watch:ci"] {
        assert_eq!(
            hold_state(&HoldFilter::Source(source.to_string()), &running),
            HoldState::Clear
        );
    }
}
