use crate::ansi::{fg, BOLD, DIM, RESET};
use crate::chat::inbox::Display;
use crate::chat::route::Shared;
use crate::markdown::{MarkdownTheme, Palette};
use crate::render::pill_style::PillStyle;
use crate::render::{render_markdown, COLOR_OFF};
use ralph_core::chat_status::{reported_state, shown_state, Listed, RunningWorker, WorkerState};
use ralph_core::wire::price::PriceOverride;
use ralph_core::wire::provider::{provider, ProviderId};
use ralph_core::wire::view::Pricing;
use ralph_core::worker::{
    activity_path, blocked_path, branch_name, decode_spawn_record, decode_status, decode_statuses,
    pending_requests, sent_path, spawn_record_path, status_path, unreported_path, waiting_path,
    workers_log_path, working_path, worktree_for_branch, ActivityMark, HarnessId, Report,
    SpawnPlacement, SpawnRecord, StatusLine, Ticket, TicketKeys,
};
use ralph_core::worker_costs::args::CostsArgs;
use ralph_core::worker_costs::views::{costs_by_view, Inputs};
use ralph_core::worker_costs::window::window_start;
use ralph_core::workers_view::{
    count_untracked, detail_view, group_reports, lines_text, not_live, parse_head, parse_numstat,
    workers_text, workers_view, Diff, GitRow, Lookup, Remote, ReportLine, RowPlacement, RowState,
    Span, Tone, View, WorkerDetail, WorkerRow, TONE_ACTIVE, TONE_BLOCKED, TONE_DONE, TONE_END,
    TONE_WAITING,
};
use ralph_server::chat::memory::{load_usage, read_optional, Store};
use ralph_server::chat::monitor::Monitor;
use ralph_server::chat::workers_remote::RemoteStatus;
use ralph_server::config::{AppConfig, WorkersSection};
use ralph_server::snapshot::{base_with, stdout_of, ORIGIN_HEAD_ARGS};
use ralph_server::tool_path::tool_command;
use ralph_server::workers::{exit_scope, running_workers};
use std::collections::{BTreeMap, HashMap};
use std::io::{self, Write};
use std::path::Path;
use std::process::Stdio;
use termimad::crossterm::style::Attribute;
use termimad::CompoundStyle;

fn git(dir: Option<&Path>, args: &[&str]) -> Option<String> {
    let mut command = tool_command("git");
    command.arg("--no-optional-locks");
    if let Some(dir) = dir {
        command.arg("-C").arg(dir);
    }
    stdout_of(command.args(args).stdin(Stdio::null())).ok()
}

fn diff_of(worktree: &Path, base: &str) -> Option<Diff> {
    let merge_base = git(Some(worktree), &["merge-base", "HEAD", base])?;
    let numstat = git(Some(worktree), &["diff", "--numstat", &merge_base])?;
    let status = git(Some(worktree), &["status", "--porcelain", "-uall"])?;
    Some(Diff {
        untracked: count_untracked(&status),
        ..parse_numstat(&numstat)
    })
}

fn found<T>(value: Option<T>) -> Lookup<T> {
    value.map_or(Lookup::Failed, Lookup::Found)
}

struct Facts {
    config: Result<AppConfig, String>,
    workers: WorkersSection,
    origin_head: std::cell::LazyCell<Option<String>>,
    reports: Option<HashMap<String, Vec<ReportLine>>>,
    porcelain: std::cell::LazyCell<Option<String>>,
}

fn status_history(store: &Path, id: &str) -> Vec<StatusLine> {
    std::fs::read_to_string(status_path(store, id))
        .map(|raw| decode_statuses(&raw))
        .unwrap_or_default()
}

fn status_line(store: &Path, id: &str) -> Option<StatusLine> {
    decode_status(&std::fs::read_to_string(status_path(store, id)).ok()?)
}

fn spawn(store: &Path, id: &str) -> Option<SpawnRecord> {
    let key = ralph_core::worker::WorkerId::parse(id).ok()?;
    decode_spawn_record(&std::fs::read_to_string(spawn_record_path(store, key.as_str())).ok()?)
}

pub(super) fn git_worker(store: &Path, id: &str) -> bool {
    spawn(store, id).is_some_and(|r| !matches!(r.placement, SpawnPlacement::InPlace { .. }))
}

fn report_of(reports: &Option<HashMap<String, Vec<ReportLine>>>, id: &str) -> Lookup<ReportLine> {
    match reports {
        None => Lookup::Failed,
        Some(reports) => reports
            .get(id)
            .and_then(|list| list.first().cloned())
            .map_or(Lookup::Missing, Lookup::Found),
    }
}

fn bare_row(
    id: &str,
    harness: HarnessId,
    state: Option<RowState>,
    report: Lookup<ReportLine>,
) -> WorkerRow {
    WorkerRow {
        id: id.to_string(),
        harness: harness.as_str().to_string(),
        state,
        pending: Vec::new(),
        report,
        status: None,
        placement: RowPlacement::Unknown,
        ticket: None,
    }
}

fn cheap_row(
    store: &Path,
    worker: &RunningWorker,
    state: Option<RowState>,
    report: Lookup<ReportLine>,
) -> (WorkerRow, Option<Ticket>) {
    let id = worker.id.as_str();
    let record = spawn(store, id);
    let ticket = record.as_ref().and_then(SpawnRecord::ticket);
    let placement = match record.map(|r| r.placement) {
        Some(SpawnPlacement::InPlace { .. }) => RowPlacement::InPlace,
        None => RowPlacement::Unknown,
        Some(_) => RowPlacement::Git(Box::new(GitRow {
            branch: branch_name(id),
            worktree: None,
            head: Lookup::Missing,
            diff: Lookup::Missing,
            behind: Lookup::Missing,
            base: None,
            pr: Remote::None,
        })),
    };
    (
        WorkerRow {
            placement,
            pending: std::fs::read_to_string(blocked_path(store, id))
                .map(|marker| pending_requests(&marker))
                .unwrap_or_default(),
            status: status_line(store, id),
            ..bare_row(id, worker.kind, state, report)
        },
        ticket,
    )
}

fn unparsed_row(
    entry: &Listed,
    states: &[WorkerState],
    reports: &Option<HashMap<String, Vec<ReportLine>>>,
) -> WorkerRow {
    bare_row(
        entry.id(),
        entry.harness(),
        reported_state(entry.id(), states),
        report_of(reports, entry.id()),
    )
}

fn listed_row(
    monitor: &Monitor,
    entry: &Listed,
    facts: &Facts,
    remote: &RemoteStatus,
) -> WorkerRow {
    match entry.worker() {
        Some(worker) => row(monitor, worker, facts, remote).0,
        None => unparsed_row(entry, &monitor.status().workers, &facts.reports),
    }
}

fn row(
    monitor: &Monitor,
    worker: &RunningWorker,
    facts: &Facts,
    remote: &RemoteStatus,
) -> (WorkerRow, Option<Ticket>) {
    let state = shown_state(worker, &monitor.status().workers);
    let report = report_of(&facts.reports, worker.id.as_str());
    let (mut row, ticket) = cheap_row(&monitor.store_dir, worker, state, report);
    let cells = remote.cells(
        &facts.workers,
        worker.id.as_str(),
        ticket.as_ref(),
        &row.placement,
    );
    row.ticket = cells.ticket;
    let RowPlacement::Git(git_row) = &mut row.placement else {
        return (row, ticket);
    };
    let tree = facts
        .porcelain
        .as_deref()
        .and_then(|porcelain| worktree_for_branch(porcelain, &git_row.branch));
    let base = tree
        .as_ref()
        .map(|_| base_with(&facts.config, facts.origin_head.as_deref()));
    let (head, diff, behind) = match (&tree, &base) {
        (Some(tree), Some(base)) => (
            found(
                git(Some(tree), &["log", "-1", "--format=%h %s"])
                    .and_then(|line| parse_head(&line)),
            ),
            found(diff_of(tree, base)),
            found(
                git(
                    Some(tree),
                    &["rev-list", "--count", &format!("HEAD..origin/{base}")],
                )
                .and_then(|count| count.parse().ok()),
            ),
        ),
        _ if facts.porcelain.is_none() => (Lookup::Failed, Lookup::Failed, Lookup::Failed),
        _ => (Lookup::Missing, Lookup::Missing, Lookup::Missing),
    };
    let worktree = tree.map(|tree| tree.display().to_string());
    git_row.worktree = worktree;
    git_row.head = head;
    git_row.diff = diff;
    git_row.behind = behind;
    git_row.base = base;
    git_row.pr = cells.pr;
    (row, ticket)
}

pub(super) fn tool_report(
    store: &Store,
    running: &[Listed],
    states: &[WorkerState],
    unread: Option<&[Report]>,
    now: chrono::DateTime<chrono::Utc>,
) -> String {
    let dir = store.dir();
    let reports = store
        .load_log_quiet()
        .ok()
        .and_then(|(entries, _)| Some(group_reports(&entries, unread?)));
    let rows: Vec<WorkerRow> = running
        .iter()
        .map(|entry| match entry.worker() {
            Some(worker) => {
                cheap_row(
                    dir,
                    worker,
                    shown_state(worker, states),
                    report_of(&reports, entry.id()),
                )
                .0
            }
            None => unparsed_row(entry, states, &reports),
        })
        .collect();
    workers_text(&rows, now)
}

fn markers(store: &Path, id: &str) -> Vec<&'static str> {
    let ended = exit_scope(store, id).is_some_and(|scope| scope.ends_worker());
    [
        ("blocked", blocked_path(store, id).exists()),
        ("waiting", waiting_path(store, id).exists()),
        ("unreported", unreported_path(store, id).exists()),
        ("sent", sent_path(store, id).exists()),
        ("working", working_path(store, id).exists()),
        ("gone", ended),
    ]
    .into_iter()
    .filter(|(_, set)| *set)
    .map(|(name, _)| name)
    .collect()
}

fn heartbeat(store: &Path, id: &str) -> Option<ActivityMark> {
    ActivityMark::parse(&std::fs::read_to_string(activity_path(store, id)).ok()?)
        .map(|mark| mark.with_working(working_path(store, id).exists()))
}

fn facts(monitor: &Monitor) -> Facts {
    let reports = monitor.store.load().ok().and_then(|(entries, _)| {
        let unread = monitor.inbox.peek().ok()?;
        Some(group_reports(&entries, &unread))
    });
    let config = AppConfig::load().map_err(|e| e.to_string());
    Facts {
        workers: config
            .as_ref()
            .map(|config| config.workers.clone())
            .unwrap_or_default(),
        config,
        origin_head: std::cell::LazyCell::new(|| git(None, &ORIGIN_HEAD_ARGS)),
        reports,
        porcelain: std::cell::LazyCell::new(|| git(None, &["worktree", "list", "--porcelain"])),
    }
}

fn wrapped(open: &str, text: &str) -> String {
    if open.is_empty() {
        text.to_string()
    } else {
        format!("{open}{text}{RESET}")
    }
}

fn paint_span(span: &Span, palette: &Palette) -> String {
    let open = match span.tone {
        Tone::Plain => String::new(),
        Tone::Name => BOLD.to_string(),
        Tone::Dim => DIM.to_string(),
        Tone::Done | Tone::Added => fg(palette.done),
        Tone::Blocked | Tone::Removed => fg(palette.blocked),
        Tone::Attention | Tone::Behind => fg(palette.waiting),
        Tone::Active => fg(palette.link),
        Tone::Sha => fg(palette.inline_code),
    };
    wrapped(&open, &span.text)
}

pub(super) fn paint_lines(lines: &[Vec<Span>], palette: &Palette, color: bool) -> String {
    if !color {
        return lines_text(lines);
    }
    lines
        .iter()
        .map(|line| {
            line.iter()
                .map(|span| paint_span(span, palette))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn table_theme(theme: &MarkdownTheme) -> MarkdownTheme {
    let mut skin = theme.skin.clone();
    skin.italic = CompoundStyle::with_attr(Attribute::Dim);
    skin.inline_code.object_style.background_color = None;
    MarkdownTheme {
        skin,
        palette: theme.palette.clone(),
        emphasis: false,
        pill_style: PillStyle::default(),
    }
}

pub(super) fn paint_tones(rendered: &str, palette: &Palette) -> String {
    let mut out = String::with_capacity(rendered.len());
    let mut open = false;
    for ch in rendered.chars() {
        let start = match ch {
            TONE_DONE => Some(palette.done),
            TONE_BLOCKED => Some(palette.blocked),
            TONE_WAITING => Some(palette.waiting),
            TONE_ACTIVE => Some(palette.link),
            _ => None,
        };
        match (ch, start) {
            (_, Some(color)) => {
                open = true;
                out.push_str(&fg(color));
            }
            (TONE_END, None) => {
                open = false;
                out.push_str(COLOR_OFF);
            }
            ('\n', None) if open => {
                open = false;
                out.push_str(COLOR_OFF);
                out.push('\n');
            }
            _ => out.push(ch),
        }
    }
    out
}

pub(super) fn shown(view: &View, display: &Display) -> String {
    match view {
        View::Table(markdown) => paint_tones(
            &render_markdown(&display.ctx, markdown, &table_theme(display.theme)),
            &display.theme.palette,
        ),
        View::Text(lines) => format!(
            "{}\n",
            paint_lines(lines, &display.theme.palette, display.color)
        ),
    }
}

pub(super) struct Ledger<'a> {
    pub usage: &'a Path,
    pub prices: &'a BTreeMap<String, PriceOverride>,
    pub tickets: &'a TicketKeys,
}

pub(super) fn costs(
    ctx: &Shared,
    ledger: &Ledger,
    args: CostsArgs,
    out: &mut dyn Write,
) -> io::Result<()> {
    let (display, store) = (ctx.display, ctx.store);
    let provider = provider(ProviderId::Anthropic);
    let pricing = Pricing {
        provider: provider.as_ref(),
        overrides: ledger.prices,
    };
    let usage = load_usage(ledger.usage);
    let workers = read_optional(&workers_log_path(store))
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let since = window_start(&chrono::Local::now(), args.window);
    match (usage, workers) {
        (Ok(usage), Ok(workers)) => write!(
            out,
            "{}",
            render_markdown(
                &display.ctx,
                &costs_by_view(
                    args.view,
                    since,
                    &Inputs {
                        usage: &usage,
                        workers: &workers,
                        tickets: ledger.tickets,
                    },
                    &pricing,
                ),
                &table_theme(display.theme)
            )
        ),
        (Err(error), _) => writeln!(out, "Could not read the usage record: {error}"),
        (_, Err(error)) => writeln!(out, "Could not read the workers record: {error}"),
    }
}

pub(super) fn run(ctx: &Shared, id: Option<&str>, out: &mut dyn Write) -> io::Result<()> {
    let (monitor, display, remote) = (ctx.monitor, ctx.display, ctx.remote);
    let running = running_workers(&monitor.store_dir);
    let facts = facts(monitor);
    let now = chrono::Utc::now();
    let width = ctx.width;
    let Some(id) = id else {
        let rows: Vec<WorkerRow> = running
            .iter()
            .map(|entry| listed_row(monitor, entry, &facts, remote))
            .collect();
        return write!(
            out,
            "{}",
            shown(
                &workers_view(&rows, now, width, facts.workers.view, display.color),
                display
            )
        );
    };
    let Some(entry) = running.iter().find(|entry| entry.id() == id) else {
        return writeln!(out, "{}", not_live(id));
    };
    let Some(worker) = entry.worker() else {
        let rows = [listed_row(monitor, entry, &facts, remote)];
        let view = workers_view(&rows, now, width, facts.workers.view, display.color);
        return write!(out, "{}", shown(&view, display));
    };
    let history = status_history(&monitor.store_dir, id);
    let (mut row, ticket) = row(monitor, worker, &facts, remote);
    row.status = history.last().cloned();
    let detail = WorkerDetail {
        row,
        markers: markers(&monitor.store_dir, id),
        heartbeat: heartbeat(&monitor.store_dir, id),
        ticket,
        history,
        reports: facts
            .reports
            .and_then(|mut reports| reports.remove(id))
            .unwrap_or_default(),
    };
    writeln!(out, "{}", detail_view(&detail, now, width))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::strip_ansi;
    use crate::markdown::MarkdownTheme;
    use crate::render::text::render_prose;
    use chrono::{DateTime, Utc};
    use ralph_core::chat_status::WorkerActivity;
    use ralph_core::worker::{
        gone_path, ChildState, ExitMark, Notice, ReportKind, ReportStatus, Scope, WorkerId,
    };
    use ralph_core::workers_view::{Head, Pr, PrState, Remote, Review, TicketRemote, TONE_MARKERS};
    use unicode_width::UnicodeWidthStr;

    fn workers_view(rows: &[WorkerRow], now: DateTime<Utc>, width: usize) -> View {
        super::workers_view(
            rows,
            now,
            width,
            ralph_core::workers_view::Layout::Table,
            false,
        )
    }

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-01-01T01:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn row(id: &str, subject: &str) -> WorkerRow {
        WorkerRow {
            id: id.into(),
            harness: "claude".into(),
            state: Some(RowState::Live(WorkerActivity::Busy)),
            pending: Vec::new(),
            report: Lookup::Found(ReportLine {
                status: ReportKind::Worker(ReportStatus::Done),
                at: "2026-01-01T00:48:00Z".into(),
                text: String::new(),
            }),
            status: None,
            placement: RowPlacement::Git(Box::new(GitRow {
                branch: branch_name(id),
                worktree: None,
                head: Lookup::Found(Head {
                    hash: "2f7f8c0".into(),
                    subject: subject.into(),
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

    fn rendered(rows: &[WorkerRow], width: usize) -> (View, String) {
        let view = workers_view(rows, now(), width);
        let text = match &view {
            View::Table(markdown) => strip_ansi(&render_prose(
                &MarkdownTheme::default().skin,
                markdown,
                width,
            )),
            View::Text(lines) => lines_text(lines),
        };
        (view, text)
    }

    fn is_table(view: &View) -> bool {
        matches!(view, View::Table(_))
    }

    #[test]
    fn termimad_tables_fit_the_estimated_width() {
        let short = [row("GUZ-844", "x"), row("GUZ-2", "y")];
        let (view, text) = rendered(&short, 160);
        assert!(is_table(&view), "{text}");
        let widest = text.lines().map(|line| line.width()).max().unwrap();
        let cells = [
            7,
            7,
            5,
            12,
            "2f7f8c0 x".len(),
            "+120 -40 3f ?2".len(),
            6,
            6,
            3,
        ];
        assert_eq!(widest, cells.iter().sum::<usize>() + 9 + 1, "{text}");
    }

    #[test]
    fn table_or_list_and_no_line_wider_than_the_width() {
        let long = [
            row(
                "GUZ-844",
                "fix(chat): exact /help, width-wrapped help and stricter help tests",
            ),
            row("GUZ-2", "feat: short"),
        ];
        for (width, table) in [(60, false), (100, true), (160, true)] {
            let (view, text) = rendered(&long, width);
            assert_eq!(is_table(&view), table, "{width} columns: {text}");
            for line in text.lines() {
                assert!(line.width() <= width, "{width} columns: {line}");
            }
        }
        let (_, cut) = rendered(&long, 100);
        assert!(cut.contains('…'), "{cut}");
        let (_, full) = rendered(&long, 160);
        assert!(full.contains("stricter help tests"), "{full}");
    }

    fn with_remote(mut row: WorkerRow) -> WorkerRow {
        row.ticket = Some(TicketRemote {
            key: row.id.clone(),
            state: Remote::Found("In Progress".into()),
        });
        let RowPlacement::Git(git) = &mut row.placement else {
            panic!("expected Git row")
        };
        git.pr = Remote::Found(Pr {
            number: 12,
            state: PrState::Open,
            draft: true,
            review: Review::Other,
            url: String::new(),
        });
        row
    }

    #[test]
    fn remote_cells_render_within_the_width_at_80_and_160_columns() {
        let rows = [
            with_remote(row(
                "GUZ-844",
                "fix(chat): a long subject for the head cell",
            )),
            row("GUZ-2", "feat: short"),
        ];
        let (view, wide) = rendered(&rows, 160);
        assert!(is_table(&view), "{wide}");
        assert!(wide.contains("TICKET") && wide.contains("PR"), "{wide}");
        assert!(
            wide.contains("In Progress") && wide.contains("#12 draft"),
            "{wide}"
        );
        let (view, narrow) = rendered(&rows, 80);
        assert!(!is_table(&view), "{narrow}");
        assert!(narrow.contains("ticket  In Progress"), "{narrow}");
        assert!(narrow.contains("pr      #12 draft"), "{narrow}");
        for (width, text) in [(160, &wide), (80, &narrow)] {
            for line in text.lines() {
                assert!(line.width() <= width, "{width} columns: {line}");
            }
        }
    }

    #[test]
    fn missing_and_failed_cells_draw_literally() {
        let mut gaps = row("GUZ-3", "z");
        gaps.report = Lookup::Missing;
        let RowPlacement::Git(git) = &mut gaps.placement else {
            panic!("expected Git row")
        };
        git.behind = Lookup::Missing;
        git.diff = Lookup::Failed;
        let (view, text) = rendered(&[gaps], 160);
        assert!(is_table(&view), "{text}");
        let drawn = text.lines().find(|l| l.contains("GUZ-3")).unwrap();
        let cells: Vec<&str> = drawn.split('│').map(str::trim).collect();
        assert_eq!(cells[4], "-", "{text}");
        assert_eq!(cells[7], "-", "{text}");
        assert_eq!(cells[6], "?", "{text}");
        assert!(!text.contains('•'), "{text}");
    }

    #[test]
    fn the_ticket_is_read_from_the_spawn_record() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(spawn(dir.path(), "GUZ-1").and_then(|r| r.ticket()), None);
        let path = spawn_record_path(dir.path(), "GUZ-1");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"ticket":"GUZ-1","tracker":"linear","at":1}"#).unwrap();
        assert_eq!(
            spawn(dir.path(), "GUZ-1")
                .and_then(|r| r.ticket())
                .map(|ticket| ticket.key),
            Some("GUZ-1".to_string())
        );
        std::fs::write(&path, "garbage").unwrap();
        assert_eq!(spawn(dir.path(), "GUZ-1").and_then(|r| r.ticket()), None);
    }

    #[test]
    fn only_a_worker_scope_mark_shows_as_gone() {
        let dir = tempfile::tempdir().unwrap();
        let mark = gone_path(dir.path(), "A");
        std::fs::create_dir_all(mark.parent().unwrap()).unwrap();
        let write = |scope| {
            let reason = "exited".to_string();
            let ended = ExitMark {
                scope,
                reason,
                notice: Notice::Pending,
            };
            std::fs::write(&mark, ended.render()).unwrap();
        };
        write(Scope::Server("pid 7".to_string()));
        assert_eq!(markers(dir.path(), "A"), Vec::<&str>::new());
        write(Scope::Worker);
        assert_eq!(markers(dir.path(), "A"), ["gone"]);
    }

    #[test]
    fn a_working_marker_is_listed_and_shows_a_background_heartbeat() {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in [
            (activity_path(dir.path(), "A"), "7 idle"),
            (ralph_core::worker::working_path(dir.path(), "A"), ""),
        ] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        assert_eq!(markers(dir.path(), "A"), ["working"]);
        assert_eq!(
            heartbeat(dir.path(), "A").map(|mark| mark.state.label()),
            Some("background")
        );
    }

    #[test]
    fn the_tool_lists_only_the_given_workers_with_state_and_report() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        assert_eq!(
            tool_report(&store, &[], &[], Some(&[]), now()),
            "no workers"
        );
        let log = "{\"role\":\"worker\",\"at\":\"2026-01-01T00:48:00Z\",\"text\":\"[worker A · done]\\nshipped\"}\n";
        std::fs::write(dir.path().join("log.jsonl"), log).unwrap();
        let running = [
            Listed::headless("A", HarnessId::Cursor),
            Listed::Worker(RunningWorker {
                child: ChildState::Exited,
                ..RunningWorker::headless(WorkerId::parse("B").unwrap(), HarnessId::Codex)
            }),
        ];
        let states = [WorkerState {
            id: "A".into(),
            state: RowState::Live(WorkerActivity::Reported(ReportKind::Worker(
                ReportStatus::Done,
            ))),
        }];
        assert_eq!(
            tool_report(&store, &running, &states, Some(&[]), now()),
            "A cursor done unknown done 12m ago\nB codex gone unknown -"
        );
    }

    #[test]
    fn the_tool_shows_an_unread_report() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let running = [Listed::headless("A", HarnessId::Claude)];
        let states = [WorkerState {
            id: "A".into(),
            state: RowState::Live(WorkerActivity::Reported(ReportKind::Worker(
                ReportStatus::Done,
            ))),
        }];
        let unread = [Report::from_worker(
            &ralph_core::worker::WorkerId::parse("A").unwrap(),
            "2026-01-01T00:48:00Z".parse().unwrap(),
            ralph_core::worker::ReportStatus::Done,
            "shipped".into(),
        )];
        let text = tool_report(&store, &running, &states, Some(&unread), now());
        assert_eq!(text, "A claude done unknown done 12m ago");
    }

    #[test]
    fn the_tool_shows_a_question_mark_when_the_inbox_cannot_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let running = [Listed::headless("A", HarnessId::Claude)];
        let text = tool_report(&store, &running, &[], None, now());
        assert_eq!(text, "A claude - unknown ?");
    }

    #[test]
    fn the_tool_shows_a_status_newer_than_the_report() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let log = "{\"role\":\"worker\",\"at\":\"2026-01-01T00:48:00Z\",\"text\":\"[worker A · done]\\nshipped\"}\n";
        std::fs::write(dir.path().join("log.jsonl"), log).unwrap();
        let status = status_path(dir.path(), "A");
        std::fs::create_dir_all(status.parent().unwrap()).unwrap();
        std::fs::write(status, "2026-01-01T00:55:00Z\nReading the tests.\n").unwrap();
        let running = [Listed::headless("A", HarnessId::Claude)];
        let text = tool_report(&store, &running, &[], Some(&[]), now());
        assert_eq!(text, "A claude - unknown Reading the tests. · 5m ago");
    }

    fn table_markdown(rows: &[WorkerRow], color: bool) -> View {
        super::workers_view(
            rows,
            now(),
            200,
            ralph_core::workers_view::Layout::Table,
            color,
        )
    }

    fn shown_plain(rows: &[WorkerRow]) -> String {
        let highlighter = crate::highlight::Highlighter::new();
        let mut ctx = crate::render::RenderContext::new(&highlighter, false);
        ctx.width = 200;
        let theme = MarkdownTheme::default();
        let display = Display {
            ctx,
            theme: &theme,
            color: false,
            ui: crate::ui_theme::UiColors::default(),
        };
        shown(&table_markdown(rows, false), &display)
    }

    fn painted_table(rows: &[WorkerRow]) -> String {
        let theme = MarkdownTheme::default();
        let skin = table_theme(&theme).skin;
        match table_markdown(rows, true) {
            View::Table(markdown) => {
                paint_tones(&render_prose(&skin, &markdown, 200), &theme.palette)
            }
            other => panic!("not a table: {other:?}"),
        }
    }

    #[test]
    fn colour_off_table_output_is_unchanged() {
        let out = shown_plain(&[row("GUZ-1", "fix: x")]);
        assert_eq!(out, concat!(
                "| ID | HARNESS | STATE | REPORT | HEAD | +/- | BEHIND | TICKET | PR |\n",
                "| --- | --- | --- | --- | --- | --- | --- | --- | --- |\n",
                "| GUZ-1 | claude | busy | done 12m ago | 2f7f8c0 fix: x | +120 -40 3f ?2 | 2 | `-` | `-` |"
            ));
    }

    #[test]
    fn colour_on_tables_paint_diff_and_behind_cells() {
        let palette = MarkdownTheme::default().palette;
        let out = painted_table(&[row("GUZ-1", "fix: x")]);
        assert!(
            out.contains(&format!("{}+120", fg(palette.done))),
            "{out:?}"
        );
        assert!(
            out.contains(&format!("{}-40", fg(palette.blocked))),
            "{out:?}"
        );
        assert!(
            out.contains(&format!("{}2", fg(palette.waiting))),
            "{out:?}"
        );
    }

    #[test]
    fn colour_on_tables_keep_equal_display_widths() {
        let rows = [
            row("GUZ-844", "fix(chat): exact /help and stricter tests"),
            row("GUZ-2", "feat: short"),
        ];
        let out = painted_table(&rows);
        let done = fg(MarkdownTheme::default().palette.done);
        assert!(out.contains(&format!("{done}+120")), "{out:?}");
        assert!(!out.chars().any(|ch| TONE_MARKERS.contains(&ch)), "{out:?}");
        let plain = strip_ansi(&out);
        let widths: Vec<usize> = plain.lines().map(|line| line.width()).collect();
        assert!(widths.len() > 3, "{plain}");
        assert!(
            widths.iter().all(|w| *w == widths[0]),
            "{widths:?}\n{plain}"
        );
    }

    #[test]
    fn paint_tones_maps_each_marker_to_its_palette_slot() {
        let palette = MarkdownTheme::default().palette;
        let cases = [
            (TONE_DONE, palette.done),
            (TONE_BLOCKED, palette.blocked),
            (TONE_WAITING, palette.waiting),
            (TONE_ACTIVE, palette.link),
        ];
        for (marker, color) in cases {
            let text = format!("a {marker}x{TONE_END} b");
            assert_eq!(
                paint_tones(&text, &palette),
                format!("a {}x{COLOR_OFF} b", fg(color))
            );
        }
    }

    #[test]
    fn paint_tones_closes_an_open_tone_at_a_newline() {
        let palette = MarkdownTheme::default().palette;
        let text = format!("{TONE_DONE}a\nb{TONE_END}\nc");
        assert_eq!(
            paint_tones(&text, &palette),
            format!("{}a{COLOR_OFF}\nb{COLOR_OFF}\nc", fg(palette.done))
        );
    }

    #[test]
    fn paint_tones_leaves_text_without_markers_alone() {
        let palette = MarkdownTheme::default().palette;
        assert_eq!(paint_tones("a\n\x1b[1mb", &palette), "a\n\x1b[1mb");
    }

    #[test]
    fn paint_tones_turns_a_stray_end_into_a_colour_reset() {
        let palette = MarkdownTheme::default().palette;
        let text = format!("a{TONE_END}b");
        assert_eq!(paint_tones(&text, &palette), format!("a{COLOR_OFF}b"));
    }

    #[test]
    fn paint_tones_lets_a_second_start_replace_the_first() {
        let palette = MarkdownTheme::default().palette;
        let text = format!("{TONE_DONE}{TONE_BLOCKED}x{TONE_END}");
        assert_eq!(
            paint_tones(&text, &palette),
            format!("{}{}x{COLOR_OFF}", fg(palette.done), fg(palette.blocked))
        );
    }

    #[test]
    fn only_a_recorded_git_worker_can_use_a_branch_with_the_same_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let running = [Listed::headless("A", HarnessId::Codex)];
        let path = spawn_record_path(dir.path(), "A");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for (raw, expected) in [
            ("bad", "unknown"),
            (r#"{"placement":"in_place","dir":"/shared"}"#, "in-place"),
            (r#"{"repo":"/repo"}"#, "worker/A"),
        ] {
            std::fs::write(&path, raw).unwrap();
            assert_eq!(
                tool_report(&store, &running, &[], Some(&[]), now()),
                format!("A codex - {expected} -")
            );
            assert_eq!(git_worker(dir.path(), "A"), expected == "worker/A");
        }
    }
}
