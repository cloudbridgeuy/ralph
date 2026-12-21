use super::draw::{draw, Palette};
use super::keys::map_key;
use super::wire::{spawn_with_poll, WireCmd};
use crate::status_theme::StatusColors;
use crate::ui_theme::UiColors;
use chrono::NaiveTime;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ralph_core::chat_pane::Size;
use ralph_core::chat_status::Status;
use ralph_core::chat_thread_id::{RowState as ThreadRowState, ThreadId, ThreadLabel, ThreadRow};
use ralph_core::program_status::{Report as ProgramReport, State as ProgramState};
use ralph_core::serve_access::ConnectTarget;
use ralph_core::serve_event_log::{EventSeq, LivenessConfig, ReplayOutcome, ServeId};
use ralph_core::threads_pane::{step, Board, BoardKey, BoardPlace, Event, Need, TurnActivity};
use ralph_core::worker::{BlockedContent, WorkerId};
use ralph_server::chat::serve_proto::{
    decode_frame, encode_frame, hello_reply_with_identity, Bar, ClientMsg, PushEvent, ServerMsg,
    Standing,
};
use ratatui::backend::TestBackend;
use ratatui::prelude::FromCrossterm;
use ratatui::style::{Color, Modifier};
use ratatui::Terminal;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

fn board_with_ask() -> Board {
    let board = Board::connecting(Size {
        columns: 67,
        rows: 13,
    });
    let (board, _) = step(board, Event::StoreName("ralph".into()));
    let (board, _) = step(
        board,
        Event::Redialed {
            at: NaiveTime::from_hms_opt(17, 42, 0).unwrap(),
        },
    );
    let (board, _) = step(
        board,
        Event::Threads(vec![ThreadRow {
            id: ThreadId::parse("t36").unwrap(),
            label: ThreadLabel::parse("2138").unwrap(),
            state: ThreadRowState::Open,
        }]),
    );
    let (board, _) = step(
        board,
        Event::Status {
            place: BoardPlace::Main,
            status: Box::new(Status::default()),
            activity: TurnActivity::Idle,
        },
    );
    let (board, _) = step(
        board,
        Event::Blocked {
            place: BoardPlace::Thread(ThreadId::parse("t36").unwrap()),
            worker: WorkerId::parse("GUZ-2128").unwrap(),
            content: Some(BlockedContent {
                request_id: "r1".into(),
                tool: "Bash".into(),
                summary: "cargo test".into(),
                options: Vec::new(),
                pending: Vec::new(),
            }),
        },
    );
    board
}

fn buffer_rows(terminal: &Terminal<TestBackend>) -> Vec<String> {
    let buf = terminal.backend().buffer();
    let width = usize::from(buf.area.width);
    buf.content()
        .chunks(width)
        .map(|row| row.iter().map(|cell| cell.symbol()).collect())
        .collect()
}

#[test]
fn test_backend_renders_ask_pill_in_warning_colour() {
    let board = board_with_ask();
    let palette = Palette {
        ui: UiColors::default(),
        status: StatusColors::default(),
    };
    let mut terminal = Terminal::new(TestBackend::new(67, 13)).unwrap();
    terminal
        .draw(|frame| draw(frame, &board, Some(&palette)))
        .unwrap();

    let warning = Color::from_crossterm(palette.ui.warning);
    let buf = terminal.backend().buffer();
    let mut ask_row = None;
    for y in 0..buf.area.height {
        let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
        if row.contains("ASK") {
            ask_row = Some((y, row));
            break;
        }
    }
    let (y, row) = ask_row.expect("ASK row rendered");
    let start = row.find("ASK").unwrap() as u16;
    for dx in 0..3u16 {
        let cell = &buf[(start + dx, y)];
        assert_eq!(cell.fg, warning, "ASK cell {dx} fg mismatch");
        assert!(cell.modifier.contains(Modifier::BOLD), "ASK should be bold");
    }
}

#[test]
fn test_backend_with_no_colour_keeps_cursor_and_pill_words() {
    let board = board_with_ask();
    let mut terminal = Terminal::new(TestBackend::new(67, 13)).unwrap();
    terminal.draw(|frame| draw(frame, &board, None)).unwrap();

    let rows = buffer_rows(&terminal);
    assert!(rows.iter().any(|row| row.contains("ASK")), "{rows:#?}");
    assert!(
        rows.iter()
            .any(|row| row.starts_with('›') && row.contains("IDLE") && row.contains("main")),
        "{rows:#?}"
    );
    let buf = terminal.backend().buffer();
    for cell in buf.content() {
        assert_eq!(cell.fg, Color::Reset, "NO_COLOR must leave fg Reset");
        assert_eq!(cell.bg, Color::Reset, "NO_COLOR must leave bg Reset");
    }
}

#[test]
fn enter_key_is_ignored_and_space_or_arrows_toggle_workers() {
    let plain = |code| KeyEvent::new(code, KeyModifiers::NONE);
    assert_eq!(map_key(plain(KeyCode::Enter)), None);
    assert_eq!(
        map_key(plain(KeyCode::Char(' '))),
        Some(BoardKey::ToggleWorkers)
    );
    assert_eq!(
        map_key(plain(KeyCode::Right)),
        Some(BoardKey::ExpandWorkers)
    );
    assert_eq!(map_key(plain(KeyCode::Left)), Some(BoardKey::FoldWorkers));
    assert_eq!(map_key(plain(KeyCode::Char('j'))), Some(BoardKey::Down));
    assert_eq!(map_key(plain(KeyCode::Down)), Some(BoardKey::Down));
    assert_eq!(map_key(plain(KeyCode::Char('k'))), Some(BoardKey::Up));
    assert_eq!(map_key(plain(KeyCode::Up)), Some(BoardKey::Up));
    assert_eq!(map_key(plain(KeyCode::Char('q'))), Some(BoardKey::Quit));
    assert_eq!(
        map_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        Some(BoardKey::Quit)
    );
}

#[test]
fn wire_client_syncs_threads_and_replays_after_drop() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("serve.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let serve_id = ServeId::new(1, 42);
    let connections = Arc::new(AtomicUsize::new(0));
    let conn_count = Arc::clone(&connections);

    let server = thread::spawn(move || {
        // First connection: greet, answer initial poll, then drop to trigger redial + replay.
        let (stream1, _) = listener.accept().unwrap();
        conn_count.fetch_add(1, Ordering::SeqCst);
        serve_conn(stream1, serve_id, false);

        // Second connection: greet same serve_id, answer Replay with a missed Blocked push, then answer poll.
        let (stream2, _) = listener.accept().unwrap();
        conn_count.fetch_add(1, Ordering::SeqCst);
        serve_conn(stream2, serve_id, true);
    });

    let handle = spawn_with_poll(
        ConnectTarget::Socket(sock),
        LivenessConfig::default(),
        Duration::from_millis(50),
    );
    let mut board = Board::connecting(Size {
        columns: 67,
        rows: 13,
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut saw_alpha = false;
    let mut saw_replay_block = false;
    while Instant::now() < deadline && !(saw_alpha && saw_replay_block) {
        if let Ok(event) = handle.events.recv_timeout(Duration::from_millis(50)) {
            let (next, effects) = step(board, event);
            board = next;
            if effects.contains(&ralph_core::threads_pane::Effect::PollNow) {
                let _ = handle.cmd.send(WireCmd::PollNow);
            }
            if board
                .threads
                .iter()
                .any(|t| t.place == BoardPlace::Thread(ThreadId::parse("t1").unwrap()))
            {
                saw_alpha = true;
            }
            if board.needs.iter().any(|n| {
                matches!(
                    n,
                    Need::Permission { worker, .. } if worker == &WorkerId::parse("GUZ-9").unwrap()
                )
            }) {
                saw_replay_block = true;
            }
        }
    }
    drop(handle);
    let _ = server.join();
    assert!(saw_alpha, "expected t1 from Threads sync");
    assert!(
        saw_replay_block,
        "expected GUZ-9 block from Replay after drop"
    );
    assert_eq!(connections.load(Ordering::SeqCst), 2);
}

fn serve_conn(stream: std::os::unix::net::UnixStream, serve_id: ServeId, send_replay: bool) {
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let mut sent_threads = false;
    while let Ok(1..) = reader.read_line(&mut line) {
        let Ok(frame) = decode_frame::<ClientMsg>(line.trim_end()) else {
            break;
        };
        line.clear();
        match frame.body {
            ClientMsg::Hello { proto } => {
                let head = if send_replay {
                    EventSeq(1)
                } else {
                    EventSeq(0)
                };
                let reply = hello_reply_with_identity(proto, None, serve_id, head);
                let _ = writer.write_all(encode_frame(frame.id, &reply).as_bytes());
            }
            ClientMsg::Replay { .. } => {
                if send_replay {
                    let push = ServerMsg::Push {
                        seq: EventSeq(1),
                        event: PushEvent::Blocked {
                            thread: None,
                            label: None,
                            worker: WorkerId::parse("GUZ-9").unwrap(),
                            content: Some(BlockedContent {
                                request_id: "r9".into(),
                                tool: "Bash".into(),
                                summary: "echo hi".into(),
                                options: Vec::new(),
                                pending: Vec::new(),
                            }),
                        },
                    };
                    let _ = writer.write_all(encode_frame(frame.id, &push).as_bytes());
                }
                let end = ServerMsg::ReplayEnd {
                    head_seq: EventSeq(1),
                    outcome: ReplayOutcome::Complete,
                };
                let _ = writer.write_all(encode_frame(frame.id, &end).as_bytes());
            }
            ClientMsg::Threads => {
                let reply = ServerMsg::Threads {
                    rows: vec![ThreadRow {
                        id: ThreadId::parse("t1").unwrap(),
                        label: ThreadLabel::parse("alpha").unwrap(),
                        state: ThreadRowState::Open,
                    }],
                };
                let _ = writer.write_all(encode_frame(frame.id, &reply).as_bytes());
                sent_threads = true;
            }
            ClientMsg::ThreadLive => {
                let reply = ServerMsg::ThreadLive {
                    open: vec![ThreadId::parse("t1").unwrap()],
                    busy: Vec::new(),
                    attached: Vec::new(),
                };
                let _ = writer.write_all(encode_frame(frame.id, &reply).as_bytes());
            }
            ClientMsg::Standing => {
                let reply = ServerMsg::Standing(Standing::default());
                let _ = writer.write_all(encode_frame(frame.id, &reply).as_bytes());
            }
            ClientMsg::Bar { .. } => {
                let reply = ServerMsg::Status {
                    report: ProgramReport {
                        state: ProgramState::Idle,
                        msg: None,
                    },
                    unread: 0,
                    blocked: Vec::new(),
                    turns: 0,
                    stage: 0,
                    bar: Some(Box::new(Bar::default())),
                };
                let _ = writer.write_all(encode_frame(frame.id, &reply).as_bytes());
                if !send_replay && sent_threads {
                    // Drop the first connection once the client has synced Threads + Bar.
                    break;
                }
            }
            _ => {}
        }
    }
}
