use super::{AskNeed, BlockNeed, Board, BoardPlace, Need};
use crate::sanitize::strip_controls;
use crate::worker::{Attention, BlockedContent, NoticeSender, Report, Sender, WorkerId};

pub(super) fn prune(board: &mut Board) {
    let open: Vec<BoardPlace> = board
        .threads
        .iter()
        .filter(|thread| thread.state == crate::chat_thread_id::RowState::Open)
        .map(|thread| thread.place.clone())
        .collect();
    board.needs.retain(|need| open.contains(need.place()));
    sort(&mut board.needs);
}

pub(super) fn replace_standing(board: &mut Board, blocked: Vec<BlockNeed>, asks: Vec<AskNeed>) {
    board
        .needs
        .retain(|need| !matches!(need, Need::Permission { .. } | Need::ChatAsk { .. }));
    for item in blocked {
        if board.is_open_place(&item.place) {
            upsert_permission(&mut board.needs, item.place, item.worker, item.content);
        }
    }
    for item in asks {
        if board.is_open_place(&item.place) {
            upsert_chat_ask(&mut board.needs, item.place, item.content);
        }
    }
    sort(&mut board.needs);
}

pub(super) fn apply_blocked(
    board: &mut Board,
    place: BoardPlace,
    worker: WorkerId,
    content: Option<BlockedContent>,
) {
    board.needs.retain(|need| {
        !matches!(
            need,
            Need::Permission { place: p, worker: w, .. } if p == &place && w == &worker
        )
    });
    if let Some(content) = content {
        if board.is_open_place(&place) {
            upsert_permission(&mut board.needs, place, worker, content);
        }
    }
    sort(&mut board.needs);
}

pub(super) fn apply_inbox(board: &mut Board, place: &BoardPlace, report: &Report, unread: usize) {
    if report.status.attention() == Attention::NeedsUser {
        if let Some(worker) = report_worker(&report.from) {
            let headline = first_line(&report.text);
            board.needs.retain(|need| {
                !matches!(
                    need,
                    Need::Report { place: p, worker: w, .. } if p == place && w == &worker
                )
            });
            board.needs.push(Need::Report {
                place: place.clone(),
                worker,
                kind: report.status,
                headline,
            });
        }
    }
    reconcile_unread(board, place, unread);
}

pub(super) fn reconcile_unread(board: &mut Board, place: &BoardPlace, unread: usize) {
    if unread == 0 {
        board.needs.retain(|need| {
            !matches!(
                need,
                Need::Report { place: p, .. } | Need::Unread { place: p, .. } if p == place
            )
        });
        sort(&mut board.needs);
        return;
    }
    let reports = board
        .needs
        .iter()
        .filter(|need| matches!(need, Need::Report { place: p, .. } if p == place))
        .count();
    board
        .needs
        .retain(|need| !matches!(need, Need::Unread { place: p, .. } if p == place));
    let extra = unread.saturating_sub(reports);
    if extra > 0 && board.is_open_place(place) {
        board.needs.push(Need::Unread {
            place: place.clone(),
            count: extra,
        });
    }
    sort(&mut board.needs);
}

fn upsert_permission(
    needs: &mut Vec<Need>,
    place: BoardPlace,
    worker: WorkerId,
    content: BlockedContent,
) {
    needs.retain(|need| {
        !matches!(
            need,
            Need::Permission { place: p, worker: w, .. } if p == &place && w == &worker
        )
    });
    needs.push(Need::Permission {
        place,
        worker,
        tool: clean(&content.tool),
        summary: first_line(&content.summary),
    });
}

fn upsert_chat_ask(needs: &mut Vec<Need>, place: BoardPlace, content: BlockedContent) {
    let tool = clean(&content.tool);
    let summary = first_line(&content.summary);
    let dup = needs.iter().any(|need| {
        matches!(
            need,
            Need::ChatAsk { place: p, tool: t, summary: s }
                if p == &place && t == &tool && s == &summary
        )
    });
    if !dup {
        needs.push(Need::ChatAsk {
            place,
            tool,
            summary,
        });
    }
}

fn report_worker(sender: &Sender) -> Option<WorkerId> {
    match sender {
        Sender::Workers(NoticeSender::Worker(id)) => Some(id.clone()),
        Sender::Workers(NoticeSender::Server { workers }) => workers.first().cloned(),
        Sender::Watch(_) | Sender::Thread(_) | Sender::External(_) => None,
    }
}

fn clean(text: &str) -> String {
    strip_controls(text).trim().to_string()
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(clean)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
}

fn rank(need: &Need) -> u8 {
    match need {
        Need::Permission { .. } => 0,
        Need::ChatAsk { .. } => 1,
        Need::Report { .. } => 2,
        Need::Unread { .. } => 3,
    }
}

fn sort_key(need: &Need) -> (u8, &BoardPlace, &str) {
    let sub = match need {
        Need::Permission { worker, .. } | Need::Report { worker, .. } => worker.as_str(),
        Need::ChatAsk { tool, .. } => tool.as_str(),
        Need::Unread { .. } => "",
    };
    (rank(need), need.place(), sub)
}

pub(super) fn sort(needs: &mut [Need]) {
    needs.sort_by(|a, b| sort_key(a).cmp(&sort_key(b)));
}
