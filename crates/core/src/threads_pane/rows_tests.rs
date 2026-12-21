use super::*;
use crate::chat_pane::Size;
use crate::chat_status::{Status, WorkerActivity, WorkerState};
use crate::chat_thread_id::{RowState as ThreadRowState, ThreadId, ThreadLabel, ThreadRow};
use crate::code_frame::Columns;
use crate::pane_style::{Pill, Tone};
use crate::worker::{BlockedContent, NoticeSender, Report, ReportKind, ReportStatus, Sender};
use crate::workers_view::RowState;
use chrono::{DateTime, NaiveTime};
use unicode_width::UnicodeWidthStr;

fn tid(raw: &str) -> ThreadId {
    ThreadId::parse(raw).unwrap()
}

fn label(raw: &str) -> ThreadLabel {
    ThreadLabel::parse(raw).unwrap()
}

fn wid(raw: &str) -> WorkerId {
    WorkerId::parse(raw).unwrap()
}

fn clock(h: u32, m: u32) -> NaiveTime {
    NaiveTime::from_hms_opt(h, m, 0).unwrap()
}

fn row(id: &str, name: &str, state: ThreadRowState) -> ThreadRow {
    ThreadRow {
        id: tid(id),
        label: label(name),
        state,
    }
}

fn busy_board() -> Board {
    let board = Board::connecting(Size {
        columns: 67,
        rows: 13,
    });
    let (board, _) = step(board, Event::StoreName("ralph".into()));
    let (board, _) = step(board, Event::Redialed { at: clock(17, 42) });
    let (board, _) = step(
        board,
        Event::Threads(vec![
            row("t36", "2138", ThreadRowState::Open),
            row("t31", "old-spike", ThreadRowState::Parked),
        ]),
    );
    let (board, _) = step(
        board,
        Event::Status {
            place: BoardPlace::Main,
            status: Box::new(Status {
                unread: 1,
                workers: vec![
                    WorkerState {
                        id: "GUZ-2135".into(),
                        state: RowState::Live(WorkerActivity::Reported(ReportKind::Worker(
                            ReportStatus::Done,
                        ))),
                    },
                    WorkerState {
                        id: "GUZ-2182".into(),
                        state: RowState::Live(WorkerActivity::Running),
                    },
                ],
                ..Status::default()
            }),
            activity: TurnActivity::Running,
        },
    );
    let (board, _) = step(
        board,
        Event::Blocked {
            place: BoardPlace::Thread(tid("t36")),
            worker: wid("GUZ-2128"),
            content: BlockedContent {
                request_id: "r1".into(),
                tool: "Bash".into(),
                summary: "cargo test --workspace".into(),
                options: Vec::new(),
                pending: Vec::new(),
            }
            .into(),
        },
    );
    let (board, _) = step(
        board,
        Event::Inbox {
            place: BoardPlace::Main,
            report: Report {
                from: Sender::Workers(NoticeSender::Worker(wid("GUZ-2182"))),
                at: DateTime::UNIX_EPOCH,
                status: ReportKind::Worker(ReportStatus::Question),
                text: "plan v1 ready".into(),
            },
            unread: 1,
        },
    );
    board
}

#[test]
fn a_parked_thread_has_no_pill() {
    let board = busy_board();
    let rendered = view(&board, Columns(67), 13);
    let parked = rendered
        .body
        .iter()
        .find(|line| line.plain().contains("old-spike"))
        .expect("parked row");
    assert!(parked.plain().contains("parked"), "{}", parked.plain());
    assert!(
        !parked
            .0
            .iter()
            .any(|part| matches!(part.tone, Tone::Pill(_))),
        "parked row must have no pill: {parked:?}"
    );
    for pill in ["IDLE", "WORK", "HOLD", "NAP", "INBOX", "ASK"] {
        assert!(!parked.plain().contains(pill), "{}", parked.plain());
    }
}

#[test]
fn no_board_row_is_wider_than_the_pane() {
    let (board, _) = step(busy_board(), Event::Key(BoardKey::ExpandWorkers));
    for width in 0..=120u16 {
        let rendered = view(&board, Columns(width), 13);
        let limit = usize::from(width);
        assert!(
            rendered.header.plain().width() <= limit,
            "width {width} header: {:?}",
            rendered.header.plain()
        );
        assert!(
            rendered.footer.plain().width() <= limit,
            "width {width} footer: {:?}",
            rendered.footer.plain()
        );
        for line in &rendered.body {
            assert!(
                line.plain().width() <= limit,
                "width {width} body: {:?}",
                line.plain()
            );
        }
    }
}

#[test]
fn narrow_pane_drops_worker_count_before_clipping_name() {
    let board = Board::connecting(Size {
        columns: 32,
        rows: 10,
    });
    let (board, _) = step(board, Event::Redialed { at: clock(17, 42) });
    let (board, _) = step(
        board,
        Event::Threads(vec![row("t1", "feature-branch", ThreadRowState::Open)]),
    );
    let (board, _) = step(
        board,
        Event::Status {
            place: BoardPlace::Thread(tid("t1")),
            status: Box::new(Status {
                workers: vec![
                    WorkerState {
                        id: "w1".into(),
                        state: RowState::Live(WorkerActivity::Running),
                    },
                    WorkerState {
                        id: "w2".into(),
                        state: RowState::Live(WorkerActivity::Running),
                    },
                ],
                ..Status::default()
            }),
            activity: TurnActivity::Idle,
        },
    );
    let wide = view(&board, Columns(67), 10);
    let wide_row = wide
        .body
        .iter()
        .find(|line| line.plain().contains("feature-branch"))
        .expect("wide row")
        .plain();
    assert!(wide_row.contains("2 workers"), "{wide_row}");

    let narrow = view(&board, Columns(28), 10);
    let narrow_row = narrow
        .body
        .iter()
        .find(|line| line.plain().contains("feature-branch"))
        .expect("narrow row keeps full name")
        .plain();
    assert!(!narrow_row.contains("workers"), "{narrow_row}");
    assert!(narrow_row.width() <= 28, "{narrow_row}");
}

#[test]
fn serve_down_keeps_dim_rows_and_shows_redial_count() {
    let (board, _) = step(busy_board(), Event::WireLost { attempt: 3 });
    let rendered = view(&board, Columns(67), 13);
    assert!(
        rendered
            .body
            .iter()
            .any(|line| line.plain().contains("main")),
        "stale rows stay visible when serve is down"
    );
    for line in &rendered.body {
        assert!(
            line.0.iter().all(|part| part.tone == Tone::Dim),
            "expected all body parts dim when serve down: {line:?}"
        );
    }
    let footer = rendered.footer.plain();
    assert!(footer.contains("serve down"), "{footer}");
    assert!(footer.contains("17:42"), "{footer}");
    assert!(footer.contains("redial 3"), "{footer}");
}

#[test]
fn expanded_workers_and_ask_pill_render_and_footer_uses_space() {
    let (board, _) = step(busy_board(), Event::Key(BoardKey::ExpandWorkers));
    let rendered = view(&board, Columns(67), 13);
    let has_ask = rendered.body.iter().any(|line| {
        line.0
            .iter()
            .any(|part| part.tone == Tone::Pill(Pill::Ask) && part.text.trim() == "ASK")
    });
    assert!(has_ask, "expected ASK pill in needs section");
    assert!(
        rendered
            .body
            .iter()
            .any(|line| line.plain().contains("GUZ-2182") && line.plain().contains("running")),
        "expected expanded worker row"
    );
    let footer = rendered.footer.plain();
    assert!(footer.contains("space workers"), "{footer}");
    assert!(!footer.contains("enter"), "{footer}");
}
