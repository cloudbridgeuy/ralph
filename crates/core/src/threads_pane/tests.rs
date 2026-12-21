use super::*;
use crate::chat_pane::Size;
use crate::chat_status::{Status, WorkerActivity, WorkerState};
use crate::chat_thread_id::{RowState as ThreadRowState, ThreadId, ThreadLabel, ThreadRow};
use crate::program_status::{Report as ProgramReport, State as ProgramState};
use crate::status_mode::Mode;
use crate::worker::{
    BlockedContent, NoticeSender, Report, ReportKind, ReportStatus, Sender, WorkerId,
};
use crate::workers_view::RowState;
use chrono::{DateTime, NaiveTime};

fn size() -> Size {
    Size {
        columns: 67,
        rows: 13,
    }
}

fn tid(raw: &str) -> ThreadId {
    ThreadId::parse(raw).unwrap()
}

fn label(raw: &str) -> ThreadLabel {
    ThreadLabel::parse(raw).unwrap()
}

fn wid(raw: &str) -> WorkerId {
    WorkerId::parse(raw).unwrap()
}

fn block(tool: &str, summary: &str) -> BlockedContent {
    BlockedContent {
        request_id: "r1".into(),
        tool: tool.into(),
        summary: summary.into(),
        options: Vec::new(),
        pending: Vec::new(),
    }
}

fn report(worker: &str, kind: ReportKind, text: &str) -> Report {
    Report {
        from: Sender::Workers(NoticeSender::Worker(wid(worker))),
        at: DateTime::UNIX_EPOCH,
        status: kind,
        text: text.into(),
    }
}

fn row(id: &str, name: &str, state: ThreadRowState) -> ThreadRow {
    ThreadRow {
        id: tid(id),
        label: label(name),
        state,
    }
}

fn clock(h: u32, m: u32) -> NaiveTime {
    NaiveTime::from_hms_opt(h, m, 0).unwrap()
}

#[test]
fn a_settled_permission_leaves_the_needs_list() {
    let board = Board::connecting(size());
    let (board, _) = step(
        board,
        Event::Threads(vec![row("t36", "2138", ThreadRowState::Open)]),
    );
    let place = BoardPlace::Thread(tid("t36"));
    let (board, _) = step(
        board,
        Event::Blocked {
            place: place.clone(),
            worker: wid("GUZ-2128"),
            content: Some(block("Bash", "cargo test")),
        },
    );
    assert_eq!(
        board.needs,
        vec![Need::Permission {
            place: place.clone(),
            worker: wid("GUZ-2128"),
            tool: "Bash".into(),
            summary: "cargo test".into(),
        }]
    );
    let (board, effects) = step(
        board,
        Event::Blocked {
            place,
            worker: wid("GUZ-2128"),
            content: None,
        },
    );
    assert!(board.needs.is_empty());
    assert!(effects.contains(&Effect::Draw));
}

#[test]
fn a_report_that_needs_the_person_is_first_in_needs() {
    let board = Board::connecting(size());
    let (board, _) = step(
        board,
        Event::Status {
            place: BoardPlace::Main,
            status: Box::new(Status {
                unread: 2,
                ..Status::default()
            }),
            activity: TurnActivity::Idle,
        },
    );
    let (board, _) = step(
        board,
        Event::Inbox {
            place: BoardPlace::Main,
            report: report(
                "GUZ-2182",
                ReportKind::Worker(ReportStatus::Done),
                "finished",
            ),
            unread: 2,
        },
    );
    assert_eq!(
        board.needs,
        vec![Need::Unread {
            place: BoardPlace::Main,
            count: 2,
        }]
    );
    let (board, _) = step(
        board,
        Event::Inbox {
            place: BoardPlace::Main,
            report: report(
                "GUZ-2182",
                ReportKind::Worker(ReportStatus::Question),
                "plan v1 ready\nnext: Go?",
            ),
            unread: 3,
        },
    );
    assert_eq!(
        board.needs,
        vec![
            Need::Report {
                place: BoardPlace::Main,
                worker: wid("GUZ-2182"),
                kind: ReportKind::Worker(ReportStatus::Question),
                headline: "plan v1 ready".into(),
            },
            Need::Unread {
                place: BoardPlace::Main,
                count: 2,
            },
        ]
    );
}

#[test]
fn serve_changed_clears_stale_needs_and_requests_standing() {
    let board = Board::connecting(size());
    let (board, _) = step(board, Event::Redialed { at: clock(17, 42) });
    let (board, _) = step(
        board,
        Event::Standing {
            blocked: vec![BlockNeed {
                place: BoardPlace::Main,
                worker: wid("GUZ-1"),
                content: block("Bash", "ls"),
            }],
            asks: vec![AskNeed {
                place: BoardPlace::Main,
                content: block("Edit", "file.rs"),
            }],
        },
    );
    assert_eq!(board.needs.len(), 2);
    let (board, effects) = step(board, Event::ServeChanged);
    assert!(board.needs.is_empty());
    assert!(effects.contains(&Effect::PollNow));
    assert!(effects.contains(&Effect::Draw));
}

#[test]
fn status_with_report_reconstructs_holding_and_running_modes() {
    let base = Status::default();
    let (hold_status, hold_act) = status_with_report(
        base.clone(),
        &ProgramReport {
            state: ProgramState::Working,
            msg: Some("holding any".into()),
        },
    );
    assert_eq!(hold_act, TurnActivity::Holding);
    assert_eq!(crate::status_mode::mode(&hold_status), Mode::Hold);

    let (work_status, work_act) = status_with_report(
        base.clone(),
        &ProgramReport {
            state: ProgramState::Working,
            msg: None,
        },
    );
    assert_eq!(work_act, TurnActivity::Running);
    assert_eq!(crate::status_mode::mode(&work_status), Mode::Work);

    let (idle_status, idle_act) = status_with_report(
        base,
        &ProgramReport {
            state: ProgramState::Idle,
            msg: None,
        },
    );
    assert_eq!(idle_act, TurnActivity::Idle);
    assert_eq!(crate::status_mode::mode(&idle_status), Mode::Idle);
}

#[test]
fn worker_state_parses_typed_worker_ids_and_skips_invalid() {
    let board = Board::connecting(size());
    let status = Status {
        workers: vec![
            WorkerState {
                id: "GUZ-2187".into(),
                state: RowState::Live(WorkerActivity::Running),
            },
            WorkerState {
                id: "bad_worker_id!".into(),
                state: RowState::Live(WorkerActivity::Running),
            },
        ],
        ..Status::default()
    };
    let (board, _) = step(
        board,
        Event::Status {
            place: BoardPlace::Main,
            status: Box::new(status),
            activity: TurnActivity::Idle,
        },
    );
    assert_eq!(
        board.threads[0].workers,
        vec![WorkerLine {
            id: wid("GUZ-2187"),
            state: RowState::Live(WorkerActivity::Running),
        }]
    );
}

#[test]
fn cursor_and_fold_keys_clamp_and_toggle() {
    let board = Board::connecting(size());
    let (board, _) = step(
        board,
        Event::Threads(vec![row("t1", "alpha", ThreadRowState::Open)]),
    );
    let (board, _) = step(board, Event::Key(BoardKey::Down));
    assert_eq!(board.cursor, 1);
    let (board, _) = step(board, Event::Key(BoardKey::Down));
    assert_eq!(board.cursor, 1);
    let (board, _) = step(board, Event::Key(BoardKey::ExpandWorkers));
    assert_eq!(board.threads[1].fold, Fold::Expanded);
    let (board, _) = step(board, Event::Key(BoardKey::FoldWorkers));
    assert_eq!(board.threads[1].fold, Fold::Folded);
    let (board, _) = step(board, Event::Key(BoardKey::ToggleWorkers));
    assert_eq!(board.threads[1].fold, Fold::Expanded);
    let (board, effects) = step(board, Event::Key(BoardKey::Quit));
    assert_eq!(effects, vec![Effect::Quit]);
    assert_eq!(board.cursor, 1);
}

#[test]
fn every_event_order_keeps_needs_on_listed_threads() {
    let side = tid("t1");
    let place = BoardPlace::Thread(side.clone());
    let alphabet = [
        Event::Threads(vec![row("t1", "side", ThreadRowState::Open)]),
        Event::Threads(vec![row("t1", "side", ThreadRowState::Parked)]),
        Event::Blocked {
            place: place.clone(),
            worker: wid("w1"),
            content: Some(block("Bash", "ls")),
        },
        Event::Blocked {
            place: place.clone(),
            worker: wid("w1"),
            content: None,
        },
        Event::Inbox {
            place: place.clone(),
            report: report("w1", ReportKind::Worker(ReportStatus::Question), "ok?"),
            unread: 1,
        },
        Event::ServeChanged,
    ];

    fn check_invariants(board: &Board, last: &Event, effects: &[Effect]) {
        assert!(!board.threads.is_empty());
        assert_eq!(board.threads[0].place, BoardPlace::Main);
        assert!(board.cursor < board.threads.len());
        for need in &board.needs {
            let p = need.place();
            let listed_open = board
                .threads
                .iter()
                .any(|t| &t.place == p && t.state == ThreadRowState::Open);
            assert!(listed_open, "need {need:?} not on an open listed thread");
        }
        if let Event::Blocked {
            place,
            worker,
            content: None,
        } = last
        {
            assert!(!board.needs.iter().any(|n| matches!(
                n,
                Need::Permission { place: p, worker: w, .. } if p == place && w == worker
            )));
        }
        if matches!(last, Event::ServeChanged) {
            assert!(board.needs.is_empty());
            assert!(effects.contains(&Effect::PollNow));
        }
    }

    fn walk(board: &Board, alphabet: &[Event], depth: usize) {
        if depth == 0 {
            return;
        }
        for event in alphabet {
            let (next, effects) = step(board.clone(), event.clone());
            check_invariants(&next, event, &effects);
            walk(&next, alphabet, depth - 1);
        }
    }

    walk(&Board::connecting(size()), &alphabet, 5);
}
