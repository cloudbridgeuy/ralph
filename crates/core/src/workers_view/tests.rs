use super::*;
use crate::chat_status::WorkerActivity;
use crate::worker::ReportStatus;
use crate::worker::{NoticeSender, WorkerId};

const BUSY: RowState = RowState::Live(WorkerActivity::Busy);

const NOW: &str = "2026-01-01T01:00:00Z";

fn workers_view(rows: &[WorkerRow], now: DateTime<Utc>, width: usize) -> View {
    super::workers_view(rows, now, width, Layout::Table, false)
}

pub(super) fn now() -> DateTime<Utc> {
    instant(NOW).unwrap()
}

fn entry(role: Role, at: &str, text: &str) -> Entry {
    Entry {
        role,
        at: at.into(),
        text: text.into(),
        corrupt: false,
    }
}

pub(super) fn line(status: &str, at: &str, text: &str) -> ReportLine {
    ReportLine {
        status: ReportKind::parse(status).unwrap(),
        at: at.into(),
        text: text.into(),
    }
}

pub(super) fn git_mut(row: &mut WorkerRow) -> &mut GitRow {
    let RowPlacement::Git(git) = &mut row.placement else {
        panic!("expected Git row")
    };
    git
}

pub(super) fn row(id: &str) -> WorkerRow {
    WorkerRow {
        id: id.into(),
        harness: "claude".into(),
        state: Some(BUSY),
        pending: Vec::new(),
        report: Lookup::Found(line("done", "2026-01-01T00:48:00Z", "")),
        status: None,
        placement: RowPlacement::Git(Box::new(GitRow {
            branch: crate::worker::branch_name(id),
            worktree: None,
            head: Lookup::Found(Head {
                hash: "2f7f8c0".into(),
                subject: "fix(chat): exact /help, width-wrapped help and stricter help tests"
                    .into(),
            }),
            diff: Lookup::Found(Diff {
                added: 120,
                deleted: 40,
                files: 3,
                untracked: 2,
            }),
            behind: Lookup::Found(2),
            base: Some("main".into()),
            pr: Remote::None,
        })),
        ticket: None,
    }
}

#[test]
fn several_reports_in_one_entry_are_split_newest_first() {
    let text = "[worker A · done]\nfirst\nmore\n\n[worker B · blocked]\nstuck\n\n[worker A · question]\nwhy?";
    let entries = [entry(Role::Worker, "2026-01-01T00:10:00Z", text)];
    let grouped = group_reports(&entries, &[]);
    assert_eq!(
        grouped["A"],
        vec![
            line("question", "2026-01-01T00:10:00Z", "why?"),
            line("done", "2026-01-01T00:10:00Z", "first\nmore"),
        ]
    );
    assert_eq!(grouped["B"].len(), 1);
}

#[test]
fn non_report_statuses_and_other_roles_are_ignored() {
    let text = "[worker A · check]\nquiet\n\n[worker A · watch]\nexit 0";
    let entries = [
        entry(Role::Worker, "2026-01-01T00:10:00Z", text),
        entry(Role::User, "2026-01-01T00:11:00Z", "[worker A · done]\nx"),
    ];
    let unread = [Report::check(
        &NoticeSender::Worker(WorkerId::parse("A").unwrap()),
        "2026-01-01T00:12:00Z".parse().unwrap(),
        "quiet".into(),
    )];
    assert!(group_reports(&entries, &unread).is_empty());
}

#[test]
fn a_check_header_ends_the_previous_report_text() {
    let text = "[worker A · done]\nreal\n\n[worker A · check]\nnoise";
    let entries = [entry(Role::Worker, "2026-01-01T00:10:00Z", text)];
    assert_eq!(group_reports(&entries, &[])["A"][0].text, "real");
}

#[test]
fn unknown_status_in_log_text_is_ignored() {
    let text = "[worker A · done]\nreal\n\n[worker A · bogus]\nnoise\n\n[worker B · bogus]\nx";
    let entries = [entry(Role::Worker, "2026-01-01T00:10:00Z", text)];
    let grouped = group_reports(&entries, &[]);
    assert_eq!(
        grouped["A"],
        vec![line("done", "2026-01-01T00:10:00Z", "real")]
    );
    assert!(!grouped.contains_key("B"));
}

#[test]
fn unread_reports_sort_with_logged_ones_by_time() {
    let entries = [entry(
        Role::Worker,
        "2026-01-01T00:30:00Z",
        "[worker A · done]\nold",
    )];
    let unread = [Report::from_worker(
        &WorkerId::parse("A").unwrap(),
        "2026-01-01T00:40:00Z".parse().unwrap(),
        crate::worker::ReportStatus::Blocked,
        "new".into(),
    )];
    let statuses: Vec<_> = group_reports(&entries, &unread)["A"]
        .iter()
        .map(|r| r.status.as_str())
        .collect();
    assert_eq!(statuses, ["blocked", "done"]);
}

#[test]
fn numstat_counts_lines_and_files_with_binary_as_zero() {
    let diff = parse_numstat("10\t2\ta.rs\n-\t-\timg.png\n5\t0\tdir/b c.rs\n");
    assert_eq!(
        diff,
        Diff {
            added: 15,
            deleted: 2,
            files: 3,
            untracked: 0
        }
    );
    assert_eq!(parse_numstat(""), Diff::default());
}

#[test]
fn untracked_counts_every_file_of_a_new_directory() {
    assert_eq!(count_untracked("?? d/a\n?? d/b\n?? d/c.rs\n M x"), 3);
}

#[test]
fn untracked_counts_only_question_mark_lines() {
    assert_eq!(count_untracked("?? a\n M b\n?? c d\nA  e"), 2);
    assert_eq!(count_untracked(""), 0);
}

#[test]
fn head_splits_hash_from_subject() {
    assert_eq!(
        parse_head("abc1234 fix: it\n"),
        Some(Head {
            hash: "abc1234".into(),
            subject: "fix: it".into()
        })
    );
    assert_eq!(parse_head("abc1234").unwrap().subject, "");
    assert_eq!(parse_head("  "), None);
}

#[test]
fn cut_uses_display_width() {
    assert_eq!(cut("abcdef", 6), "abcdef");
    assert_eq!(cut("abcdef", 4), "abc…");
    assert_eq!(cut("漢字漢字", 5), "漢字…");
    assert_eq!(cut("abc", 0), "");
}

#[test]
fn empty_workers_print_a_plain_line() {
    for layout in [Layout::Table, Layout::List] {
        assert_eq!(
            super::workers_view(&[], now(), 80, layout, false),
            View::Text(vec![vec![plain(NO_WORKERS)]])
        );
    }
}

#[test]
fn layout_selects_a_table_or_blocks_on_wide_screens() {
    let rows = [row("GUZ-1")];
    assert!(matches!(
        super::workers_view(&rows, now(), 160, Layout::Table, false),
        View::Table(_)
    ));
    assert_eq!(
        list_text(super::workers_view(&rows, now(), 160, Layout::List, false)),
        "● GUZ-1 · claude · busy\n  report  done 12m ago\n  head    2f7f8c0 fix(chat): exact /help, width-wrapped help and stricter help tests\n  diff    +120 -40 in 3 files ?2 · 2 behind origin/main\n  ticket  -\n  pr      -"
    );
}

#[test]
fn table_fallback_matches_list_layout_on_narrow_screens() {
    let rows = [row("GUZ-1")];
    let list = super::workers_view(&rows, now(), 80, Layout::List, false);
    assert!(matches!(list, View::Text(_)));
    assert_eq!(
        super::workers_view(&rows, now(), 80, Layout::Table, false),
        list
    );
}

fn list_text(view: View) -> String {
    match view {
        View::Text(lines) => lines_text(&lines),
        other => panic!("not a list: {other:?}"),
    }
}

fn cell(cells: &[Vec<Span>; COLUMNS], index: usize) -> String {
    spans_text(&cells[index])
}

fn table_of(view: View) -> String {
    match view {
        View::Table(markdown) => markdown,
        other => panic!("not a table: {other:?}"),
    }
}

#[test]
fn wide_screens_get_a_table_with_the_full_subject() {
    let markdown = table_of(workers_view(&[row("GUZ-1")], now(), 160));
    assert_eq!(
        markdown,
        "| ID | HARNESS | STATE | REPORT | HEAD | +/- | BEHIND | TICKET | PR |\n| --- | --- | --- | --- | --- | --- | --- | --- | --- |\n| GUZ-1 | claude | busy | done 12m ago | 2f7f8c0 fix(chat): exact /help, width-wrapped help and stricter help tests | +120 -40 3f ?2 | 2 | `-` | `-` |"
    );
}

#[test]
fn the_subject_is_cut_before_the_table_gives_up() {
    let markdown = table_of(workers_view(&[row("GUZ-1")], now(), 100));
    assert!(markdown.contains("…"), "{markdown}");
    assert!(table_width(&HEADERS, &[table_cells(&row("GUZ-1"), now(), 20)]) <= 100);
}

#[test]
fn narrow_screens_get_a_list_cut_to_width() {
    let text = list_text(workers_view(&[row("GUZ-1")], now(), 80));
    assert_eq!(
        text,
        "● GUZ-1 · claude · busy\n  report  done 12m ago\n  head    2f7f8c0 fix(chat): exact /help, width-wrapped help and stricter help …\n  diff    +120 -40 in 3 files ?2 · 2 behind origin/main\n  ticket  -\n  pr      -"
    );
    for width in [10, 30, 80] {
        let text = list_text(workers_view(&[row("GUZ-1")], now(), width));
        assert!(text.lines().all(|l| l.width() <= width), "{text}");
    }
}

#[test]
fn missing_and_failed_values_show_dash_and_question_mark() {
    let mut gone = row("A");
    gone.state = None;
    gone.report = Lookup::Missing;
    git_mut(&mut gone).head = Lookup::Missing;
    git_mut(&mut gone).diff = Lookup::Failed;
    git_mut(&mut gone).behind = Lookup::Failed;
    let cells = table_cells(&gone, now(), 99);
    assert_eq!(cell(&cells, 2), "-");
    assert_eq!(cell(&cells, 3), "-");
    assert_eq!(cell(&cells, 4), "-");
    assert_eq!(cell(&cells, 5), "?");
    assert_eq!(cell(&cells, 6), "?");
    let text = list_text(workers_view(&[gone], now(), 20));
    assert!(text.contains("diff    ? · ?"), "{text}");
}

#[test]
fn behind_text_names_the_remote_tracking_ref() {
    assert_eq!(
        spans_text(&behind_text(git_mut(&mut row("A")))),
        "2 behind origin/main"
    );
    let mut bare = row("A");
    git_mut(&mut bare).base = None;
    assert_eq!(spans_text(&behind_text(git_mut(&mut bare))), "2 behind");
    git_mut(&mut bare).behind = Lookup::Failed;
    assert_eq!(spans_text(&behind_text(git_mut(&mut bare))), "?");
}

#[test]
fn dash_cells_are_escaped_in_the_markdown() {
    let mut gone = row("A");
    gone.report = Lookup::Missing;
    git_mut(&mut gone).behind = Lookup::Missing;
    let View::Table(markdown) = workers_view(&[gone], now(), 400) else {
        panic!("not a table");
    };
    assert!(markdown.contains("| `-` | 2f7f8c0"), "{markdown}");
    assert!(markdown.ends_with("| `-` |"), "{markdown}");
}

#[test]
fn untracked_count_is_omitted_at_zero() {
    let mut clean = row("A");
    git_mut(&mut clean).diff = Lookup::Found(Diff {
        added: 1,
        deleted: 0,
        files: 1,
        untracked: 0,
    });
    assert_eq!(cell(&table_cells(&clean, now(), 99), 5), "+1 -0 1f");
    assert!(spans_text(&row_lines(&clean, now())[2].1).starts_with("+1 -0 in 1 file ·"));
}

#[test]
fn pipes_in_a_subject_do_not_split_table_cells() {
    let mut piped = row("A");
    git_mut(&mut piped).head = Lookup::Found(Head {
        hash: "abc".into(),
        subject: "a | b".into(),
    });
    assert_eq!(cell(&table_cells(&piped, now(), 99), 4), "abc a ¦ b");
}

pub(super) fn with_status(mut row: WorkerRow) -> WorkerRow {
    row.status = Some(StatusLine {
        at: "2026-01-01T00:55:00Z".into(),
        text: "Reading the tests.".into(),
    });
    row
}

#[test]
fn a_status_replaces_the_report_cell_with_text_and_age() {
    let cells = table_cells(&with_status(row("A")), now(), 99);
    assert_eq!(cell(&cells, 3), "Reading the tests. · 5m ago");
    assert_eq!(
        spans_text(&row_lines(&with_status(row("A")), now())[0].1),
        "Reading the tests. · 5m ago"
    );
}

#[test]
fn a_row_without_status_falls_back_to_the_latest_report() {
    assert_eq!(cell(&table_cells(&row("A"), now(), 99), 3), "done 12m ago");
    assert_eq!(
        spans_text(&row_lines(&row("A"), now())[0].1),
        "done 12m ago"
    );
}

#[test]
fn a_report_newer_than_the_status_is_shown_instead() {
    let mut newer = with_status(row("A"));
    newer.report = Lookup::Found(line("done", "2026-01-01T00:58:00Z", ""));
    assert_eq!(cell(&table_cells(&newer, now(), 99), 3), "done 2m ago");
    assert_eq!(spans_text(&row_lines(&newer, now())[0].1), "done 2m ago");
}

#[test]
fn equal_times_and_unparsable_report_times_keep_the_report() {
    let mut same = with_status(row("A"));
    same.report = Lookup::Found(line("done", "2026-01-01T00:55:00Z", ""));
    assert_eq!(cell(&table_cells(&same, now(), 99), 3), "done 5m ago");
    same.report = Lookup::Found(line("done", "garbage", ""));
    assert!(!is_newer("2026-01-01T00:55:00Z", "garbage"));
    assert_eq!(shown_status(&same), None);
}

#[test]
fn times_compare_across_offsets() {
    assert!(is_newer(
        "2026-01-01T00:55:00Z",
        "2026-01-01T01:50:00+01:00"
    ));
    assert!(!is_newer(
        "2026-01-01T00:55:00Z",
        "2026-01-01T00:40:00-01:00"
    ));
}

#[test]
fn a_status_shows_when_there_is_no_report_to_compare() {
    for report in [Lookup::Missing, Lookup::Failed] {
        let mut r = with_status(row("A"));
        r.report = report;
        assert_eq!(
            cell(&table_cells(&r, now(), 99), 3),
            "Reading the tests. · 5m ago"
        );
    }
}

#[test]
fn a_long_status_is_cut_and_the_table_stays_a_table() {
    let mut long = with_status(row("GUZ-1"));
    let text = "s".repeat(120);
    long.status = Some(StatusLine {
        at: "2026-01-01T00:55:00Z".into(),
        text: text.clone(),
    });
    let markdown = table_of(workers_view(&[long.clone()], now(), 140));
    assert!(markdown.contains("…"), "{markdown}");
    assert!(!markdown.contains(&text));
    assert!(markdown.lines().all(|l| l.width() <= 140), "{markdown}");
    let list = list_text(workers_view(&[long], now(), 40));
    assert!(!list.contains(&text));
}

#[test]
fn a_wide_screen_keeps_a_long_status_whole() {
    let mut long = with_status(row("GUZ-1"));
    let text = "s".repeat(120);
    long.status = Some(StatusLine {
        at: "2026-01-01T00:55:00Z".into(),
        text: text.clone(),
    });
    assert!(table_of(workers_view(&[long], now(), 400)).contains(&text));
}

fn with_remote(mut row: WorkerRow) -> WorkerRow {
    row.ticket = Some(TicketRemote {
        key: row.id.clone(),
        state: Remote::Found("In Progress".into()),
    });
    git_mut(&mut row).pr = Remote::Found(Pr {
        number: 12,
        state: PrState::Open,
        draft: false,
        review: Review::Approved,
        url: "https://github.com/o/r/pull/12".into(),
    });
    row
}

#[test]
fn the_table_at_160_columns_has_the_ticket_and_pr_cells() {
    let markdown = table_of(workers_view(&[with_remote(row("GUZ-1"))], now(), 160));
    let last = markdown.lines().last().unwrap();
    assert!(
        last.ends_with("| 2 | In Progress | #12 approved |"),
        "{markdown}"
    );
    assert!(markdown.contains("stricter help tests"), "{markdown}");
}

#[test]
fn at_130_columns_the_subject_is_cut_before_the_new_columns() {
    let markdown = table_of(workers_view(&[with_remote(row("GUZ-1"))], now(), 130));
    assert!(markdown.contains('…'), "{markdown}");
    assert!(
        markdown.contains("| In Progress | #12 approved |"),
        "{markdown}"
    );
}

#[test]
fn the_list_at_80_columns_has_ticket_and_pr_lines_within_the_width() {
    let text = list_text(workers_view(&[with_remote(row("GUZ-1"))], now(), 80));
    assert!(text.contains("\n  ticket  In Progress\n"), "{text}");
    assert!(text.ends_with("\n  pr      #12 approved"), "{text}");
    assert!(text.lines().all(|l| l.width() <= 80), "{text}");
}

#[test]
fn pending_and_failed_remote_cells_show_in_the_row() {
    let mut waiting = row("GUZ-1");
    waiting.ticket = Some(TicketRemote {
        key: "GUZ-1".into(),
        state: Remote::Pending,
    });
    git_mut(&mut waiting).pr = Remote::Failed;
    let cells = table_cells(&waiting, now(), 99);
    assert_eq!(cell(&cells, 7), "…");
    assert_eq!(cell(&cells, 8), "?");
}

#[test]
fn not_live_names_the_id() {
    assert_eq!(not_live("X-1"), "No live worker X-1. /workers lists them.");
}

#[test]
fn behind_is_toned_only_above_zero() {
    let tone = |count| {
        let mut r = row("A");
        let git = git_mut(&mut r);
        git.behind = Lookup::Found(count);
        behind_text(git)[0].tone
    };
    assert_eq!(tone(0), Tone::Dim);
    assert_eq!(tone(3), Tone::Behind);
}

#[test]
fn styled_tables_mark_name_sha_and_dim_fields_without_changing_widths() {
    let rows = [row("GUZ-1")];
    let plain_md = table_of(super::workers_view(&rows, now(), 160, Layout::Table, false));
    let marked_md = table_of(super::workers_view(&rows, now(), 160, Layout::Table, true));
    assert!(
        marked_md.contains(&format!(
            "| **GUZ-1** | *claude* | {TONE_ACTIVE}busy{TONE_END} | {TONE_DONE}done{TONE_END} *12m ago* | `2f7f8c0` fix(chat)"
        )),
        "{marked_md}"
    );
    assert!(
        marked_md.ends_with(&format!("| {TONE_WAITING}2{TONE_END} | *-* | *-* |")),
        "{marked_md}"
    );
    let narrow = |styled| list_text(super::workers_view(&rows, now(), 80, Layout::Table, styled));
    assert_eq!(narrow(true), narrow(false));
    assert!(plain_md.contains("| GUZ-1 | claude |"));
}

#[test]
fn cut_spans_keep_the_cut_text_of_the_plain_line() {
    let spans = vec![plain("ab"), dim("cdef")];
    for width in [0, 1, 3, 6, 9] {
        assert_eq!(
            spans_text(&cut_spans(spans.clone(), width)),
            cut("abcdef", width)
        );
    }
}

#[test]
fn workers_text_is_one_plain_line_per_worker() {
    let mut gone = row("GUZ-2");
    gone.state = Some(RowState::Gone);
    gone.report = Lookup::Missing;
    let mut unknown = row("GUZ-3");
    unknown.harness = "codex".into();
    unknown.state = None;
    unknown.report = Lookup::Failed;
    let rows = [row("GUZ-1"), gone, unknown];
    assert_eq!(
        workers_text(&rows, now()),
        "GUZ-1 claude busy worker/GUZ-1 done 12m ago\n\
         GUZ-2 claude gone worker/GUZ-2 -\n\
         GUZ-3 codex - worker/GUZ-3 ?"
    );
}

#[test]
fn workers_text_lists_every_pending_permission_request() {
    let mut blocked = row("B");
    blocked.state = Some(RowState::Live(WorkerActivity::Permission));
    blocked.pending = vec!["a".into(), "b".into()];
    assert_eq!(
        workers_text(&[blocked], now()),
        "B claude permission requests=a,b worker/B done 12m ago"
    );
}

#[test]
fn workers_text_shows_a_newer_status_with_its_age() {
    let mut busy = with_status(row("B"));
    busy.harness = "codex".into();
    assert_eq!(
        workers_text(&[busy], now()),
        "B codex busy worker/B Reading the tests. · 5m ago"
    );
}

#[test]
fn workers_text_keeps_a_multiline_status_on_one_line() {
    let mut busy = row("B");
    busy.status = Some(StatusLine {
        at: "2026-01-01T00:55:00Z".into(),
        text: "first\r\nsecond\nthird".into(),
    });
    let text = workers_text(&[busy], now());
    assert_eq!(text.lines().count(), 1);
    assert!(!text.contains('\r'));
    assert_eq!(text, "B claude busy worker/B first second third · 5m ago");
}

#[test]
fn workers_text_collapses_whitespace_and_drops_tone_markers() {
    let mut busy = row("B");
    busy.status = Some(StatusLine {
        at: "2026-01-01T00:55:00Z".into(),
        text: format!("a{TONE_DONE}  b\t\tc{TONE_END}"),
    });
    assert_eq!(
        workers_text(&[busy], now()),
        "B claude busy worker/B a b c · 5m ago"
    );
}

#[test]
fn workers_text_shows_a_long_status_whole() {
    let long = "word ".repeat(30).trim_end().to_string();
    let mut busy = row("B");
    busy.status = Some(StatusLine {
        at: "2026-01-01T00:55:00Z".into(),
        text: long.clone(),
    });
    assert_eq!(
        workers_text(&[busy], now()),
        format!("B claude busy worker/B {long} · 5m ago")
    );
}

#[test]
fn workers_text_shows_the_report_when_the_status_is_older() {
    let mut busy = row("B");
    busy.status = Some(StatusLine {
        at: "2026-01-01T00:40:00Z".into(),
        text: "Old note.".into(),
    });
    assert_eq!(
        workers_text(&[busy], now()),
        "B claude busy worker/B done 12m ago"
    );
}

#[test]
fn workers_text_without_workers_says_so() {
    assert_eq!(workers_text(&[], now()), "no workers");
}

fn tone_row(id: &str, state: RowState, behind: usize) -> WorkerRow {
    let mut r = row(id);
    r.state = Some(state);
    git_mut(&mut r).behind = Lookup::Found(behind);
    r
}

fn styled_table(rows: &[WorkerRow]) -> String {
    table_of(super::workers_view(rows, now(), 200, Layout::Table, true))
}

#[test]
fn styled_diff_cells_mark_added_and_removed_counts() {
    let markdown = styled_table(&[row("GUZ-1")]);
    assert!(
        markdown.contains(&format!(
            "{TONE_DONE}+120{TONE_END} {TONE_BLOCKED}-40{TONE_END} 3f"
        )),
        "{markdown}"
    );
}

#[test]
fn styled_behind_marks_waiting_above_zero_and_keeps_zero_dim() {
    let markdown = styled_table(&[tone_row("GUZ-1", BUSY, 2), tone_row("GUZ-2", BUSY, 0)]);
    let lines: Vec<&str> = markdown.lines().collect();
    assert!(
        lines[2].contains(&format!("| {TONE_WAITING}2{TONE_END} |")),
        "{markdown}"
    );
    assert!(lines[3].contains("| *0* |"), "{markdown}");
}

#[test]
fn styled_state_cells_mark_their_tones() {
    let report = |status| RowState::Live(WorkerActivity::Reported(ReportKind::Worker(status)));
    let states = [
        (
            report(ReportStatus::Done),
            format!("{TONE_DONE}done{TONE_END}"),
        ),
        (
            report(ReportStatus::Blocked),
            format!("{TONE_BLOCKED}blocked{TONE_END}"),
        ),
        (
            report(ReportStatus::Question),
            format!("{TONE_WAITING}question{TONE_END}"),
        ),
        (
            RowState::Live(WorkerActivity::Permission),
            format!("{TONE_WAITING}permission{TONE_END}"),
        ),
        (
            RowState::Live(WorkerActivity::Running),
            format!("{TONE_ACTIVE}running{TONE_END}"),
        ),
        (
            RowState::Live(WorkerActivity::Busy),
            format!("{TONE_ACTIVE}busy{TONE_END}"),
        ),
        (RowState::Live(WorkerActivity::Idle), "*idle*".to_string()),
        (
            RowState::Live(WorkerActivity::Reported(ReportKind::Check)),
            "check".to_string(),
        ),
        (RowState::Gone, "gone".to_string()),
    ];
    for (state, cell) in states {
        let markdown = styled_table(&[tone_row("GUZ-1", state, 2)]);
        assert!(
            markdown.contains(&format!("| {cell} |")),
            "{cell}: {markdown}"
        );
    }
}

#[test]
fn tone_markers_in_a_subject_are_stripped_from_the_table() {
    let mut worker = row("GUZ-1");
    git_mut(&mut worker).head = Lookup::Found(Head {
        hash: "2f7f8c0".into(),
        subject: format!("fix {TONE_DONE}evil{TONE_END} {TONE_BLOCKED}x"),
    });
    let markdown = styled_table(&[worker]);
    assert!(markdown.contains("fix evil x"), "{markdown}");
    let clean = styled_table(&[row("GUZ-1")]);
    let count = |text: &str| text.chars().filter(|ch| TONE_MARKERS.contains(ch)).count();
    assert_eq!(count(&markdown), count(&clean), "{markdown}");
}

#[test]
fn unstyled_tables_have_no_tone_markers() {
    let markdown = table_of(workers_view(&[row("GUZ-1")], now(), 200));
    assert!(
        !markdown.chars().any(|ch| TONE_MARKERS.contains(&ch)),
        "{markdown}"
    );
}

#[test]
fn a_shared_row_cannot_inherit_refs_or_a_pr() {
    let mut worker = with_remote(row("GUZ-846"));
    for (placement, label) in [
        (RowPlacement::InPlace, "in-place"),
        (RowPlacement::Unknown, "unknown"),
    ] {
        worker.placement = placement;
        let text = workers_text(std::slice::from_ref(&worker), now());
        assert!(text.contains(label) && !text.contains("worker/"));
        let table = table_of(workers_view(std::slice::from_ref(&worker), now(), 200));
        assert!(table.contains(label) && !table.contains("2f7f8c0"));
        let lines = row_lines(&worker, now());
        assert!(lines
            .iter()
            .all(|(field, _)| !matches!(*field, "pr" | "head" | "diff")));
    }
}
