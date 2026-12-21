use super::{Board, BoardLink, BoardPlace, Fold, Need, ThreadLine, TurnActivity, WorkerLine};
use crate::chat_status::WorkerActivity;
use crate::chat_thread_id::RowState as ThreadRowState;
use crate::chat_thread_table::ThreadLive;
use crate::code_frame::Columns;
use crate::pane_style::{clip, rule_header, Line, Part, Pill, RuleHeader, Tone};
use crate::status_mode::Mode;
use crate::worker::{ReportKind, ReportStatus};
use crate::workers_view::RowState;
use unicode_width::UnicodeWidthStr;

const FOOTER_HINT: &str = " j/k move · space workers · q quit";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardView {
    pub header: Line,
    pub body: Vec<Line>,
    pub footer: Line,
}

pub fn view(board: &Board, width: Columns, height: u16) -> BoardView {
    let limit = usize::from(width.0);
    let header = header_line(board, width);
    let footer = footer_line(board, width);
    let body_cap = usize::from(height.saturating_sub(2));
    if limit == 0 || body_cap == 0 {
        return BoardView {
            header,
            body: Vec::new(),
            footer,
        };
    }

    let mut all = Vec::new();
    if !board.needs.is_empty() {
        all.push(rule_header(
            &RuleHeader {
                title: "needs you",
                origin: None,
                tail: None,
            },
            width,
        ));
        for need in &board.needs {
            all.push(need_line(need, width));
        }
    }
    all.push(rule_header(
        &RuleHeader {
            title: "threads",
            origin: None,
            tail: None,
        },
        width,
    ));

    let mut cursor_row = all.len();
    for (idx, thread) in board.threads.iter().enumerate() {
        if idx == board.cursor {
            cursor_row = all.len();
        }
        all.push(thread_line(thread, idx == board.cursor, width));
        if thread.fold == Fold::Expanded && thread.state == ThreadRowState::Open {
            for worker in &thread.workers {
                all.push(worker_line(worker, width));
            }
        }
    }

    let start = if all.len() > body_cap && cursor_row >= body_cap {
        (cursor_row + 1 - body_cap).min(all.len() - body_cap)
    } else {
        0
    };
    let mut body: Vec<Line> = all.into_iter().skip(start).take(body_cap).collect();
    if !board.link.is_live() {
        for line in &mut body {
            dim_line(line);
        }
    }

    BoardView {
        header,
        body,
        footer,
    }
}

fn header_line(board: &Board, width: Columns) -> Line {
    let limit = usize::from(width.0);
    let store = board.store_name.as_deref().unwrap_or("ralph");
    let worker_count: usize = board.threads.iter().map(|t| t.workers.len()).sum();
    let thread_count = board.threads.len();
    let need_count = board.needs.len();

    let mut stats = Vec::new();
    if need_count > 0 {
        stats.push(format!("{need_count} need you"));
    }
    stats.push(plural(thread_count, "thread", "threads"));
    if worker_count > 0 {
        stats.push(plural(worker_count, "worker", "workers"));
    }
    let summary = stats.join(" · ");
    let left_len = " THREADS  ".width() + store.width();

    let mut parts = vec![
        part(Tone::Title, " THREADS"),
        part(Tone::Plain, format!("  {store}")),
    ];
    if left_len + 2 + summary.width() <= limit {
        let gap = limit - left_len - summary.width();
        parts.push(part(Tone::Plain, " ".repeat(gap)));
        parts.push(part(
            if need_count > 0 {
                Tone::Attention
            } else {
                Tone::Dim
            },
            summary,
        ));
    }
    let mut line = fit_line(parts, limit);
    if !board.link.is_live() {
        dim_line(&mut line);
    }
    line
}

fn need_line(need: &Need, width: Columns) -> Line {
    let limit = usize::from(width.0);
    let parts = match need {
        Need::Permission {
            place,
            worker,
            tool,
            summary,
        } => {
            let detail = tool_detail(tool, summary);
            vec![
                part(Tone::Plain, " "),
                part(Tone::Pill(Pill::Ask), format!("{:<5}", Pill::Ask.label())),
                part(Tone::Plain, format!("  {} · {}  ", place.name(), worker)),
                part(Tone::Dim, detail),
            ]
        }
        Need::ChatAsk {
            place,
            tool,
            summary,
        } => {
            let detail = tool_detail(tool, summary);
            vec![
                part(Tone::Plain, " "),
                part(Tone::Pill(Pill::Ask), format!("{:<5}", Pill::Ask.label())),
                part(Tone::Plain, format!("  {}  ", place.name())),
                part(Tone::Dim, detail),
            ]
        }
        Need::Report {
            place,
            worker,
            kind,
            headline,
        } => {
            let (glyph, tone) = report_mark(*kind);
            let detail = if headline.is_empty() {
                kind.as_str().to_string()
            } else {
                format!("{} · {headline}", kind.as_str())
            };
            vec![
                part(Tone::Plain, " "),
                part(tone, format!("{glyph:<5}")),
                part(Tone::Plain, format!("  {} · {}  ", place.name(), worker)),
                part(Tone::Dim, detail),
            ]
        }
        Need::Unread { place, count } => vec![
            part(Tone::Plain, " "),
            part(
                Tone::Pill(Pill::Mode(Mode::Inbox)),
                format!("{:<5}", Mode::Inbox.label()),
            ),
            part(Tone::Plain, format!("  {}  ", place.name())),
            part(Tone::Attention, format!("{count} unread")),
        ],
    };
    fit_line(parts, limit)
}

fn thread_line(thread: &ThreadLine, selected: bool, width: Columns) -> Line {
    let limit = usize::from(width.0);
    let cursor = if selected { "›" } else { " " };
    let mut parts = vec![part(
        if selected { Tone::Title } else { Tone::Plain },
        cursor,
    )];

    if thread.state == ThreadRowState::Parked {
        parts.push(part(Tone::Plain, "       "));
    } else if let Some(mode) = thread.mode {
        parts.push(part(
            Tone::Pill(Pill::Mode(mode)),
            format!("{:<5}", mode.label()),
        ));
        parts.push(part(Tone::Plain, "  "));
    } else {
        parts.push(part(Tone::Plain, "       "));
    }

    let name = thread_display_name(thread);
    let busy_dot = thread.state == ThreadRowState::Open
        && (thread.live == ThreadLive::Busy || thread.activity != TurnActivity::Idle);
    let prefix_w = parts_width(&parts);
    let dot_w = if busy_dot { 2 } else { 0 };

    let mut tails: Vec<Vec<Part>> = Vec::new();
    if thread.state == ThreadRowState::Parked {
        tails.push(vec![part(Tone::Dim, "  parked")]);
    } else {
        if let Some(act) = activity_label(thread.activity) {
            tails.push(vec![part(Tone::Dim, format!("  {act}"))]);
        }
        if !thread.workers.is_empty() {
            let mut w_parts = vec![part(
                Tone::Dim,
                format!("  {}", plural(thread.workers.len(), "worker", "workers")),
            )];
            if thread.workers.iter().any(worker_needs_attention) {
                w_parts.push(part(Tone::Blocked, " ✗"));
            }
            tails.push(w_parts);
        }
        if thread.unread > 0 {
            tails.push(vec![part(
                Tone::Attention,
                format!("  📬 {}", thread.unread),
            )]);
        }
    }

    let name_w = name.width();
    let mut kept = tails;
    while !kept.is_empty() {
        let tail_w: usize = kept.iter().map(|t| parts_width(t)).sum();
        if prefix_w + name_w + dot_w + tail_w <= limit {
            break;
        }
        kept.remove(0);
    }

    let tail_w: usize = kept.iter().map(|t| parts_width(t)).sum();
    let name_room = limit.saturating_sub(prefix_w + dot_w + tail_w);
    let shown_name = clip(&name, Columns(u16::try_from(name_room).unwrap_or(u16::MAX)));
    parts.push(part(
        if thread.state == ThreadRowState::Parked {
            Tone::Dim
        } else {
            Tone::Plain
        },
        shown_name,
    ));
    if busy_dot && prefix_w + name.width().min(name_room) + dot_w + tail_w <= limit {
        parts.push(part(Tone::Active, " ●"));
    }
    for tail in kept {
        parts.extend(tail);
    }
    fit_line(parts, limit)
}

fn worker_line(worker: &WorkerLine, width: Columns) -> Line {
    let limit = usize::from(width.0);
    let (glyph, tone) = worker_mark(worker.state);
    let parts = vec![
        part(Tone::Plain, "   "),
        part(tone, glyph),
        part(Tone::Plain, format!(" {}  ", worker.id)),
        part(tone, worker.state.as_str()),
    ];
    fit_line(parts, limit)
}

fn footer_line(board: &Board, width: Columns) -> Line {
    let limit = usize::from(width.0);
    let (status_text, status_tone) = match &board.link {
        BoardLink::Live { at } => (format!("serve live · {}", at.format("%H:%M")), Tone::Dim),
        BoardLink::Down {
            last_seen: Some(at),
            attempt,
        } => (
            format!(
                "serve down (last seen {} · redial {attempt})",
                at.format("%H:%M")
            ),
            Tone::Attention,
        ),
        BoardLink::Down {
            last_seen: None,
            attempt,
        } => (format!("serve down (redial {attempt})"), Tone::Attention),
        BoardLink::Lost { reason, .. } => (format!("serve lost: {reason}"), Tone::Blocked),
    };

    let right_w = status_text.width();
    let left_w = FOOTER_HINT.width();
    let parts = if left_w + 2 + right_w <= limit {
        let gap = limit - left_w - right_w;
        vec![
            part(Tone::Dim, FOOTER_HINT),
            part(Tone::Plain, " ".repeat(gap)),
            part(status_tone, status_text),
        ]
    } else if right_w < limit {
        vec![part(Tone::Plain, " "), part(status_tone, status_text)]
    } else {
        vec![part(status_tone, status_text)]
    };
    fit_line(parts, limit)
}

fn thread_display_name(thread: &ThreadLine) -> String {
    match (&thread.place, &thread.label) {
        (BoardPlace::Main, _) => "main".to_string(),
        (BoardPlace::Thread(id), Some(label)) if label.as_str() != id.as_str() => {
            format!("{} {}", id.as_str(), label.as_str())
        }
        (BoardPlace::Thread(id), _) => id.as_str().to_string(),
    }
}

fn activity_label(activity: TurnActivity) -> Option<&'static str> {
    match activity {
        TurnActivity::Running => Some("turn running"),
        TurnActivity::Holding => Some("holding"),
        TurnActivity::Idle => None,
    }
}

fn worker_needs_attention(worker: &WorkerLine) -> bool {
    matches!(
        worker.state,
        RowState::Live(
            WorkerActivity::Permission
                | WorkerActivity::Reported(ReportKind::Worker(
                    ReportStatus::Blocked | ReportStatus::Question
                ))
        )
    )
}

fn worker_mark(state: RowState) -> (&'static str, Tone) {
    match state {
        RowState::Live(WorkerActivity::Reported(ReportKind::Worker(ReportStatus::Done))) => {
            ("✓", Tone::Done)
        }
        RowState::Live(WorkerActivity::Reported(ReportKind::Worker(ReportStatus::Blocked))) => {
            ("✗", Tone::Blocked)
        }
        RowState::Live(WorkerActivity::Reported(ReportKind::Worker(ReportStatus::Question)))
        | RowState::Live(WorkerActivity::Permission) => ("?", Tone::Attention),
        RowState::Live(WorkerActivity::Running | WorkerActivity::Busy) => ("●", Tone::Active),
        RowState::Live(WorkerActivity::Reported(_) | WorkerActivity::Idle) | RowState::Gone => {
            ("·", Tone::Dim)
        }
    }
}

fn report_mark(kind: ReportKind) -> (&'static str, Tone) {
    match kind {
        ReportKind::Worker(ReportStatus::Blocked) => ("✗", Tone::Blocked),
        ReportKind::Worker(ReportStatus::Question) => ("?", Tone::Attention),
        ReportKind::Worker(ReportStatus::Done) => ("✓", Tone::Done),
        _ => ("!", Tone::Attention),
    }
}

fn tool_detail(tool: &str, summary: &str) -> String {
    match (tool.is_empty(), summary.is_empty()) {
        (false, false) => format!("{tool}: {summary}"),
        (false, true) => tool.to_string(),
        (true, false) => summary.to_string(),
        (true, true) => String::new(),
    }
}

fn plural(n: usize, singular: &str, plural: &str) -> String {
    if n == 1 {
        format!("1 {singular}")
    } else {
        format!("{n} {plural}")
    }
}

fn part(tone: Tone, text: impl Into<String>) -> Part {
    Part {
        text: text.into(),
        tone,
    }
}

fn parts_width(parts: &[Part]) -> usize {
    parts.iter().map(|p| p.text.width()).sum()
}

fn dim_line(line: &mut Line) {
    for p in &mut line.0 {
        p.tone = Tone::Dim;
    }
}

fn fit_line(parts: Vec<Part>, limit: usize) -> Line {
    if limit == 0 {
        return Line(Vec::new());
    }
    let mut out = Vec::new();
    let mut used = 0usize;
    for p in parts {
        if used >= limit {
            break;
        }
        let w = p.text.width();
        if used + w <= limit {
            used += w;
            out.push(p);
        } else {
            let room = limit - used;
            let cut = clip(&p.text, Columns(u16::try_from(room).unwrap_or(u16::MAX)));
            if !cut.is_empty() {
                out.push(Part {
                    text: cut,
                    tone: p.tone,
                });
            }
            break;
        }
    }
    Line(out)
}
