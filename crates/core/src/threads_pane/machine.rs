use super::needs::{apply_blocked, apply_inbox, prune, reconcile_unread, replace_standing};
use super::{
    Board, BoardKey, BoardLink, BoardPlace, Effect, Event, Fold, ThreadLine, TurnActivity,
    WorkerLine,
};
use crate::chat_hold::HoldFilter;
use crate::chat_status::Status;
use crate::chat_thread_id::{RowState as ThreadRowState, ThreadId, ThreadLabel, ThreadRow};
use crate::chat_thread_table::ThreadLive;
use crate::program_status::{Report as ProgramReport, State as ProgramState};
use crate::status_mode::mode;
use crate::status_queue::QueueCell;
use crate::worker::WorkerId;
use std::collections::{BTreeSet, HashMap};

pub fn status_with_report(mut status: Status, report: &ProgramReport) -> (Status, TurnActivity) {
    if report
        .msg
        .as_deref()
        .is_some_and(|msg| msg.starts_with("holding "))
    {
        status.hold = Some(HoldFilter::Any);
        (status, TurnActivity::Holding)
    } else if report.state == ProgramState::Working {
        status.queue = Some(QueueCell {
            running: true,
            count: 0,
            held: false,
        });
        (status, TurnActivity::Running)
    } else {
        (status, TurnActivity::Idle)
    }
}

pub fn step(mut board: Board, event: Event) -> (Board, Vec<Effect>) {
    match event {
        Event::StoreName(name) => {
            board.store_name = (!name.is_empty()).then_some(name);
            (board, vec![Effect::Draw])
        }
        Event::Threads(rows) => {
            apply_threads(&mut board, rows);
            (board, vec![Effect::Draw])
        }
        Event::Live {
            open,
            busy,
            attached,
        } => {
            apply_live(&mut board, &open, &busy, &attached);
            (board, vec![Effect::Draw])
        }
        Event::Status {
            place,
            status,
            activity,
        } => {
            if apply_status(&mut board, &place, *status, activity) {
                (board, vec![Effect::Draw])
            } else {
                (board, Vec::new())
            }
        }
        Event::Standing { blocked, asks } => {
            replace_standing(&mut board, blocked, asks);
            (board, vec![Effect::Draw])
        }
        Event::Inbox {
            place,
            report,
            unread,
        } => {
            if let Some(thread) = board
                .threads
                .iter_mut()
                .find(|t| t.place == place && t.state == ThreadRowState::Open)
            {
                thread.unread = unread;
                apply_inbox(&mut board, &place, &report, unread);
                (board, vec![Effect::Draw])
            } else {
                (board, Vec::new())
            }
        }
        Event::Blocked {
            place,
            worker,
            content,
        } => {
            apply_blocked(&mut board, place, worker, content);
            (board, vec![Effect::Draw])
        }
        Event::Key(key) => {
            let effects = apply_key(&mut board, key);
            (board, effects)
        }
        Event::Resized(size) => {
            board.size = size;
            (board, vec![Effect::Draw])
        }
        Event::WireLost { attempt } => {
            let last_seen = board.link.last_seen();
            board.link = BoardLink::Down { last_seen, attempt };
            (board, vec![Effect::Draw])
        }
        Event::Redialed { at } => {
            board.link = BoardLink::Live { at };
            (board, vec![Effect::Draw])
        }
        Event::ServeChanged => {
            board.needs.clear();
            for thread in &mut board.threads {
                thread.mode = None;
                thread.activity = TurnActivity::Idle;
                thread.unread = 0;
                thread.workers.clear();
                thread.live = ThreadLive::Idle;
            }
            (board, vec![Effect::PollNow, Effect::Draw])
        }
        Event::GaveUp(reason) => {
            let last_seen = board.link.last_seen();
            board.link = BoardLink::Lost { last_seen, reason };
            (board, vec![Effect::Draw])
        }
        Event::Clock(at) => {
            if matches!(board.link, BoardLink::Live { .. }) {
                board.link = BoardLink::Live { at };
                (board, vec![Effect::Draw])
            } else {
                (board, Vec::new())
            }
        }
    }
}

fn apply_threads(board: &mut Board, rows: Vec<ThreadRow>) {
    let selected = board
        .threads
        .get(board.cursor)
        .map(|thread| thread.place.clone());
    let mut existing: HashMap<BoardPlace, ThreadLine> = board
        .threads
        .drain(..)
        .map(|thread| (thread.place.clone(), thread))
        .collect();
    let main = existing
        .remove(&BoardPlace::Main)
        .unwrap_or_else(ThreadLine::main);
    let mut side: Vec<ThreadLine> = rows
        .into_iter()
        .filter(|row| row.state != ThreadRowState::Merged)
        .map(|row| {
            let place = BoardPlace::Thread(row.id.clone());
            match existing.remove(&place) {
                Some(mut prev) => {
                    prev.label = Some(row.label);
                    prev.state = row.state;
                    if row.state == ThreadRowState::Parked {
                        prev.live = ThreadLive::Idle;
                        prev.activity = TurnActivity::Idle;
                        prev.mode = None;
                        prev.unread = 0;
                        prev.workers.clear();
                        prev.fold = Fold::Folded;
                    }
                    prev
                }
                None => ThreadLine::from_row(row),
            }
        })
        .collect();
    sort_side(&mut side);
    board.threads.push(main);
    board.threads.extend(side);
    restore_cursor(board, selected.as_ref());
    prune(board);
}

fn apply_live(board: &mut Board, open: &[ThreadId], busy: &[ThreadId], attached: &[ThreadId]) {
    let selected = board
        .threads
        .get(board.cursor)
        .map(|thread| thread.place.clone());
    let open_set: BTreeSet<&ThreadId> = open.iter().collect();
    let busy_set: BTreeSet<&ThreadId> = busy.iter().collect();
    let attached_set: BTreeSet<&ThreadId> = attached.iter().collect();
    for thread in &mut board.threads {
        let Some(id) = thread.place.thread_id() else {
            continue;
        };
        thread.live = if thread.state == ThreadRowState::Parked || !open_set.contains(id) {
            ThreadLive::Idle
        } else if busy_set.contains(id) {
            ThreadLive::Busy
        } else if attached_set.contains(id) {
            ThreadLive::Attached
        } else {
            ThreadLive::Idle
        };
    }
    if board.threads.len() > 1 {
        sort_side(&mut board.threads[1..]);
    }
    restore_cursor(board, selected.as_ref());
}

fn apply_status(
    board: &mut Board,
    place: &BoardPlace,
    status: Status,
    activity: TurnActivity,
) -> bool {
    let Some(thread) = board
        .threads
        .iter_mut()
        .find(|t| &t.place == place && t.state == ThreadRowState::Open)
    else {
        return false;
    };
    let computed_mode = mode(&status);
    let unread = status.unread;
    let workers = status
        .workers
        .into_iter()
        .filter_map(|worker| {
            WorkerId::parse(&worker.id).ok().map(|id| WorkerLine {
                id,
                state: worker.state,
            })
        })
        .collect();
    thread.activity = activity;
    thread.mode = Some(computed_mode);
    thread.unread = unread;
    thread.workers = workers;
    reconcile_unread(board, place, unread);
    true
}

fn apply_key(board: &mut Board, key: BoardKey) -> Vec<Effect> {
    match key {
        BoardKey::Up => {
            let next = board.cursor.saturating_sub(1);
            if next != board.cursor {
                board.cursor = next;
                vec![Effect::Draw]
            } else {
                Vec::new()
            }
        }
        BoardKey::Down => {
            let last = board.threads.len().saturating_sub(1);
            let next = (board.cursor + 1).min(last);
            if next != board.cursor {
                board.cursor = next;
                vec![Effect::Draw]
            } else {
                Vec::new()
            }
        }
        BoardKey::ToggleWorkers => {
            if let Some(thread) = board.threads.get_mut(board.cursor) {
                thread.fold = thread.fold.toggle();
                vec![Effect::Draw]
            } else {
                Vec::new()
            }
        }
        BoardKey::ExpandWorkers => set_fold(board, Fold::Expanded),
        BoardKey::FoldWorkers => set_fold(board, Fold::Folded),
        BoardKey::Quit => vec![Effect::Quit],
    }
}

fn set_fold(board: &mut Board, fold: Fold) -> Vec<Effect> {
    let Some(thread) = board.threads.get_mut(board.cursor) else {
        return Vec::new();
    };
    if thread.fold != fold {
        thread.fold = fold;
        vec![Effect::Draw]
    } else {
        Vec::new()
    }
}

fn side_rank(thread: &ThreadLine) -> u8 {
    match (thread.state, thread.live) {
        (ThreadRowState::Open, ThreadLive::Busy) => 0,
        (ThreadRowState::Open, ThreadLive::Attached) => 1,
        (ThreadRowState::Open, ThreadLive::Idle) => 2,
        (ThreadRowState::Parked, _) => 3,
        (ThreadRowState::Merged, _) => 4,
    }
}

fn sort_side(side: &mut [ThreadLine]) {
    side.sort_by(|a, b| {
        let a_label = a.label.as_ref().map_or("", ThreadLabel::as_str);
        let b_label = b.label.as_ref().map_or("", ThreadLabel::as_str);
        (side_rank(a), a_label, a.place.name()).cmp(&(side_rank(b), b_label, b.place.name()))
    });
}

fn restore_cursor(board: &mut Board, selected: Option<&BoardPlace>) {
    if let Some(target) = selected {
        if let Some(idx) = board.threads.iter().position(|t| &t.place == target) {
            board.cursor = idx;
            return;
        }
    }
    board.cursor = board.cursor.min(board.threads.len().saturating_sub(1));
}
