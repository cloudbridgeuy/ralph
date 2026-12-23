use super::*;
use crate::ansi::{BOLD, DIM, RESET};
use crate::worker::{ChildState, HarnessId, WorkerId};

fn full() -> HoldProgress {
    HoldProgress {
        id: WorkerId::parse("GUZ-1162").unwrap(),
        harness: HarnessId::Codex,
        model: crate::worker::parse_display_model("openai/gpt-6"),
        activity: Some(ActivityState::Running),
        rebase: Some((9, 15)),
        commits: Some(3),
        status: None,
    }
}

fn now() -> DateTime<Utc> {
    "2026-12-20T12:00:00Z".parse().unwrap()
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
fn color_off_is_plain_and_color_on_styles_name_and_facts() {
    assert!(!line(&full(), 845, 120, false).contains('\x1b'));
    assert_eq!(
        line(&full(), 845, 120, true),
        format!("{BOLD}GUZ-1162{RESET}{DIM} · held 14m · busy · rebase 9/15 · 3 commits · codex · openai/gpt-6{RESET}")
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
fn five_fit_without_summary() {
    let workers = vec![full(); 5];
    assert_eq!(
        lines(
            &workers,
            0,
            Layout {
                width: 80,
                slots: 5,
                color: false,
                now: now(),
            }
        )
        .len(),
        5
    );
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
        lines(
            &many,
            845,
            Layout {
                width: 80,
                slots: 4,
                color: false,
                now: now(),
            }
        ),
        [
            "W0 · held 14m · codex",
            "W1 · held 14m · codex",
            "W2 · held 14m · codex",
            "+2 more"
        ]
    );
    assert_eq!(
        lines(
            &many[..3],
            845,
            Layout {
                width: 80,
                slots: 4,
                color: false,
                now: now(),
            }
        )
        .len(),
        3
    );
    assert!(lines(
        &[],
        845,
        Layout {
            width: 80,
            slots: 4,
            color: false,
            now: now(),
        }
    )
    .is_empty());
    assert_eq!(
        lines(
            &many,
            845,
            Layout {
                width: 80,
                slots: 4,
                color: true,
                now: now(),
            }
        )
        .last()
        .unwrap(),
        &format!("{DIM}+2 more{RESET}")
    );
}

#[test]
fn layout_handles_small_and_unknown_heights() {
    let many = vec![full(); 5];
    let layout = |width, slots| Layout {
        width,
        slots,
        color: false,
        now: now(),
    };
    assert_eq!(lines(&many, 0, layout(80, 4)).last().unwrap(), "+2 more");
    assert_eq!(lines(&many, 0, layout(80, 1)), ["+5 more"]);
    assert_eq!(lines(&many[..1], 0, layout(80, 1)).len(), 1);
    assert!(lines(&many, 0, layout(80, 0)).is_empty());
    assert!(lines(&many, 0, layout(0, 5)).is_empty());
    assert_eq!(lines(&many, 0, layout(2, 1)), ["+5"]);
    assert_eq!(
        Dimensions {
            columns: 80,
            height: None
        }
        .slots(),
        4
    );
    assert_eq!(
        Dimensions {
            columns: 80,
            height: std::num::NonZeroU16::new(1)
        }
        .slots(),
        0
    );
}

#[test]
fn redraw_accounts_for_old_wraps_and_clamps_to_height() {
    let shown = vec!["new".to_string()];
    let size = Dimensions {
        columns: 5,
        height: None,
    };
    assert_eq!(
        redraw(&shown, &[10, 3], "BAR\n", 12, size),
        "\x1b[5A\r\x1b[Jnew\nBAR"
    );
    let small = Dimensions {
        columns: 5,
        height: std::num::NonZeroU16::new(3),
    };
    assert_eq!(
        redraw(&[], &[10, 3], "BAR", 12, small),
        "\x1b[2A\r\x1b[JBAR"
    );
    assert_eq!(redraw(&[], &[], "BAR", 0, size), "\r\x1b[JBAR");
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

fn reporting(id: &str, text: &str) -> HoldProgress {
    HoldProgress {
        id: WorkerId::parse(id).unwrap(),
        model: None,
        activity: None,
        rebase: None,
        commits: None,
        status: Some(HeldStatus {
            at: "2026-12-20T11:54:00Z".to_string(),
            text: text.to_string(),
        }),
        ..full()
    }
}

fn silent(id: &str) -> HoldProgress {
    HoldProgress {
        status: None,
        ..reporting(id, "")
    }
}

fn rows(workers: &[HoldProgress], width: usize, slots: usize, color: bool) -> Vec<String> {
    lines(
        workers,
        42,
        Layout {
            width,
            slots,
            color,
            now: now(),
        },
    )
}

#[test]
fn a_status_sentence_adds_a_second_line_with_its_age() {
    let workers = [reporting("A", "Fixing the store check"), silent("B")];
    assert_eq!(
        rows(&workers, 80, 9, false),
        [
            "A · held 42s · codex",
            "  Fixing the store check · 6m ago",
            "B · held 42s · codex",
        ]
    );
}

#[test]
fn the_status_line_is_normal_and_stripped_of_controls() {
    let workers = [reporting("A", "one\x1b\r\ntwo")];
    assert_eq!(
        rows(&workers, 80, 9, true)[1],
        format!("  one two{DIM} · 6m ago{RESET}")
    );
}

#[test]
fn a_long_status_is_cut_before_the_age() {
    let workers = [reporting("A", "Fixing the store check")];
    assert_eq!(rows(&workers, 20, 9, false)[1], "  Fixing t… · 6m ago");
    assert_eq!(rows(&workers, 8, 9, false)[1], "  Fixin…");
}

#[test]
fn slots_count_terminal_rows_and_keep_a_worker_whole() {
    let workers = [reporting("A", "a"), reporting("B", "b"), silent("C")];
    assert_eq!(rows(&workers, 80, 5, false).len(), 5);
    assert_eq!(
        rows(&workers, 80, 4, false),
        ["A · held 42s · codex", "  a · 6m ago", "+2 more"]
    );
    assert_eq!(rows(&workers, 80, 2, false), ["+3 more"]);
}

#[test]
fn styled_worker_rows() {
    let workers = [reporting("A", "ok"), silent("B"), silent("C")];
    assert_eq!(
        rows(&workers, 80, 3, true),
        [
            format!("{BOLD}A{RESET}{DIM} · held 42s · codex{RESET}"),
            format!("  ok{DIM} · 6m ago{RESET}"),
            format!("{DIM}+2 more{RESET}"),
        ]
    );
}

#[test]
fn plain_worker_rows() {
    let workers = [reporting("A", "ok"), silent("B")];
    assert_eq!(
        rows(&workers, 80, 3, false),
        [
            "A · held 42s · codex",
            "  ok · 6m ago",
            "B · held 42s · codex"
        ]
    );
    assert_eq!(rows(&workers, 80, 2, false), ["+2 more"]);
}

#[test]
fn narrow_facts_keep_their_style() {
    assert_eq!(
        line(&full(), 845, 25, true),
        format!("{BOLD}GUZ-1162{RESET}{DIM} · held 14m{RESET}")
    );
}

#[test]
fn truncated_name_is_bold() {
    assert_eq!(line(&full(), 845, 5, true), format!("{BOLD}GUZ-…{RESET}"));
}

#[test]
fn truncated_update_keeps_the_age_dim() {
    assert_eq!(
        rows(&[reporting("A", "Fixing the store check")], 20, 9, true)[1],
        format!("  Fixing t…{DIM} · 6m ago{RESET}")
    );
}

#[test]
fn clipped_age_is_dim() {
    assert_eq!(
        rows(&[reporting("A", "ok")], 9, 9, true)[1],
        format!("  ok{DIM} · 6…{RESET}")
    );
}

#[test]
fn plain_rows_match_at_every_width() {
    let worker = [reporting("A", "ok")];
    let status = "  ok · 6m ago";
    for width in 0..=100 {
        let plain = rows(&worker, width, 9, false);
        let styled: Vec<_> = rows(&worker, width, 9, true)
            .into_iter()
            .map(|row| row.replace(BOLD, "").replace(DIM, "").replace(RESET, ""))
            .collect();
        assert_eq!(styled, plain, "width {width}");
        if width == 0 {
            assert!(plain.is_empty());
            continue;
        }
        if width == 1 {
            assert_eq!(plain, ["A"]);
            continue;
        }
        let header = if width >= 20 {
            "A · held 42s · codex"
        } else if width >= 12 {
            "A · held 42s"
        } else {
            "A"
        };
        let update = if width >= 13 {
            status.to_string()
        } else {
            format!("{}…", status.chars().take(width - 1).collect::<String>())
        };
        assert_eq!(plain, [header.to_string(), update], "width {width}");
    }
}
