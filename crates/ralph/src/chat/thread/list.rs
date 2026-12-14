//! The thread listing: gathers a row per thread and prints the table.

use super::{read_meta, thread_dir};
use crate::chat::inbox::Display;
use crate::chat::workers::shown;
use crate::highlight::Highlighter;
use crate::markdown::MarkdownTheme;
use crate::render::RenderContext;
use crate::ui_theme::UiColors;
use ralph_core::chat_socket::{serve_socket_path, StoreKey};
use ralph_core::chat_thread::{ThreadId, THREADS_DIR};
use ralph_core::chat_thread_table::{
    resolve_live, sort_rows, threads_view, LiveSignals, ThreadLive, ThreadRow, ThreadState,
    ThreadTableOpts,
};
use ralph_core::worker::INBOX_DIR;
use ralph_server::chat::claim::is_claimed;
use ralph_server::chat::memory::Store;
use ralph_server::chat::serve_proto::{decode_frame, encode_frame, ClientMsg, ServerMsg, VERSION};
use ralph_server::wire::store::default_runtime_root;
use ralph_server::worker_mcp::Inbox;
use ralph_server::workers::canonical_store;
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, BufRead, BufReader, IsTerminal, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

const PROBE_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ServeLive {
    pub open: BTreeSet<ThreadId>,
    pub busy: BTreeSet<ThreadId>,
    pub attached: BTreeSet<ThreadId>,
}

pub struct ListProbe<'a> {
    pub workers: &'a dyn Fn(&ThreadId) -> usize,
    pub live: &'a dyn Fn(&ThreadId) -> ThreadLive,
    pub current: Option<&'a ThreadId>,
}

#[cfg(test)]
impl<'a> ListProbe<'a> {
    pub fn idle(workers: &'a dyn Fn(&ThreadId) -> usize) -> Self {
        Self {
            workers,
            live: &|_| ThreadLive::Idle,
            current: None,
        }
    }
}

pub(crate) fn probe_serve(socket: &Path) -> Option<ServeLive> {
    let mut stream = UnixStream::connect(socket).ok()?;
    stream.set_read_timeout(Some(PROBE_TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(PROBE_TIMEOUT)).ok()?;
    for (id, msg) in [
        (1, ClientMsg::Hello { proto: VERSION }),
        (2, ClientMsg::ThreadLive),
    ] {
        stream.write_all(encode_frame(id, &msg).as_bytes()).ok()?;
    }
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let mut greeted = false;
    loop {
        line.clear();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let frame = decode_frame::<ServerMsg>(&line).ok()?;
        if !greeted {
            if frame.id != 1 || !matches!(frame.body, ServerMsg::Hello { .. }) {
                return None;
            }
            greeted = true;
            continue;
        }
        if frame.id == 0 {
            continue;
        }
        return match frame.body {
            ServerMsg::ThreadLive {
                open,
                busy,
                attached,
            } => Some(ServeLive {
                open: open.into_iter().collect(),
                busy: busy.into_iter().collect(),
                attached: attached.into_iter().collect(),
            }),
            _ => None,
        };
    }
}

pub(crate) fn serve_live_for(main: &Path) -> Option<ServeLive> {
    let root = default_runtime_root().ok()?;
    let socket = serve_socket_path(&root, &StoreKey::of(&canonical_store(main.to_path_buf())));
    probe_serve(&socket)
}

pub(crate) fn probe_live(main: &Path, served: Option<&ServeLive>, id: &ThreadId) -> ThreadLive {
    if let Some(served) = served.filter(|served| served.open.contains(id)) {
        return resolve_live(LiveSignals {
            served: true,
            busy: served.busy.contains(id),
            attached: served.attached.contains(id),
            claimed: false,
            pending_turn: false,
        });
    }
    let dir = thread_dir(main, id);
    let claimed = is_claimed(&dir);
    let pending_turn = claimed && Store::new(dir).pending_turn().ok().flatten().is_some();
    resolve_live(LiveSignals {
        served: false,
        busy: false,
        attached: false,
        claimed,
        pending_turn,
    })
}

pub fn rows(main: &Path, probe: &ListProbe<'_>) -> io::Result<Vec<ThreadRow>> {
    let entries = match fs::read_dir(main.join(THREADS_DIR)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut rows = Vec::new();
    for name in entries.filter_map(|entry| ThreadId::parse(entry.ok()?.file_name().to_str()?).ok())
    {
        let dir = thread_dir(main, &name);
        let Ok(meta) = read_meta(&dir) else {
            continue;
        };
        let label = meta.label(&name);
        let state = match (meta.merged, meta.parked) {
            (Some(merged), _) => ThreadState::Merged(merged.at),
            (None, Some(parked)) => ThreadState::Parked(parked.at),
            (None, None) => ThreadState::Open,
        };
        rows.push(ThreadRow {
            id: name.to_string(),
            state,
            live: (probe.live)(&name),
            current: probe.current == Some(&name),
            base: meta.base,
            created: meta.created,
            last: log_mtime(&dir),
            messages: Store::new(dir.clone()).log_len()?,
            workers: (probe.workers)(&name),
            unread: Inbox::new(dir.join(INBOX_DIR)).unread_count()?,
            name: label.to_string(),
        });
    }
    sort_rows(&mut rows);
    Ok(rows)
}

pub(in crate::chat) fn listing(
    rows: &[ThreadRow],
    display: &Display,
    width: usize,
    empty: &str,
    merged: bool,
) -> String {
    let opts = ThreadTableOpts {
        now: chrono::Utc::now(),
        // Plain output is piped or logged: keep every column rather than fit a width.
        width: if display.color { width } else { usize::MAX },
        styled: display.color,
        merged,
    };
    match threads_view(rows, &opts) {
        Some(view) => shown(&view, display).trim_end_matches('\n').to_string(),
        None => empty.to_string(),
    }
}

pub(in crate::chat) fn default_listing(
    rows: &[ThreadRow],
    width: usize,
    empty: &str,
    merged: bool,
) -> String {
    let color = io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let highlighter = Highlighter::new();
    let theme = MarkdownTheme::default();
    let display = Display {
        ctx: RenderContext::new(&highlighter, color)
            .with_links(crate::render::stdout_links(io::stdout().is_terminal())),
        theme: &theme,
        color,
        ui: UiColors::default(),
    };
    listing(rows, &display, width, empty, merged)
}

fn log_mtime(dir: &Path) -> Option<String> {
    let modified = fs::metadata(dir.join("log.jsonl")).ok()?.modified().ok()?;
    Some(chrono::DateTime::<chrono::Utc>::from(modified).to_rfc3339())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::thread::tests::{forked, name};
    use crate::chat::thread::{ensure, park_thread};
    use ralph_core::chat_thread::merged_report;

    #[test]
    fn rows_gather_state_counts_and_the_log_mtime() {
        let (_root, main, dir) = forked();
        let auth = name("auth");
        ensure(&main, &name("b-side")).unwrap();
        Inbox::new(dir.join(INBOX_DIR))
            .post(&merged_report(&auth, "a", chrono::DateTime::UNIX_EPOCH), 0)
            .unwrap();
        park_thread(&main, &name("b-side"), Vec::new).unwrap();
        let workers = |n: &ThreadId| usize::from(n.as_str() == "auth") * 3;
        let rows = rows(&main, &ListProbe::idle(&workers)).unwrap();
        assert_eq!(rows.len(), 2);
        let (auth_row, side) = (&rows[0], &rows[1]);
        assert_eq!(auth_row.name, "auth");
        assert_eq!(auth_row.state, ThreadState::Open);
        assert_eq!((auth_row.base, auth_row.messages), (2, 1));
        assert_eq!((auth_row.workers, auth_row.unread), (3, 1));
        let modified = fs::metadata(dir.join("log.jsonl"))
            .unwrap()
            .modified()
            .unwrap();
        let expected = chrono::DateTime::<chrono::Utc>::from(modified).to_rfc3339();
        assert_eq!(auth_row.last, Some(expected));
        assert_eq!(side.name, "b-side");
        assert!(matches!(side.state, ThreadState::Parked(_)));
        assert_eq!(side.last, None);
    }

    #[test]
    fn colour_off_prints_every_column_whatever_the_width() {
        let (_root, main, _dir) = forked();
        let highlighter = Highlighter::new();
        let theme = MarkdownTheme::default();
        let display = Display {
            ctx: RenderContext::new(&highlighter, false),
            theme: &theme,
            color: false,
            ui: UiColors::default(),
        };
        let listed = rows(&main, &ListProbe::idle(&|_| 0)).unwrap();
        let text = listing(&listed, &display, 20, "none", false);
        let header = text.lines().next().unwrap();
        assert!(header.ends_with("| WORKERS | UNREAD |"), "{text}");
    }

    #[test]
    fn listing_prints_a_table_or_the_empty_message() {
        let (_root, main, _dir) = forked();
        let highlighter = Highlighter::new();
        let theme = MarkdownTheme::default();
        let display = Display {
            ctx: RenderContext::new(&highlighter, false),
            theme: &theme,
            color: false,
            ui: UiColors::default(),
        };
        let listed = rows(&main, &ListProbe::idle(&|_| 0)).unwrap();
        let text = listing(&listed, &display, 200, "none", false);
        assert!(text.starts_with("| ID | NAME | STATE | FORK |"), "{text}");
        assert!(text.contains("| auth | auth | open | #2 |"), "{text}");
        assert!(!text.ends_with('\n'));
        assert_eq!(listing(&[], &display, 200, "none", false), "none");
        assert_eq!(
            listing(&listed, &display, 200, "no merged", true),
            "no merged"
        );
    }

    #[test]
    fn listing_hides_merged_by_default_and_keeps_open_parked_and_closed_awaiting_merge() {
        use crate::chat::thread::{view_thread, write_meta};
        use ralph_core::chat_thread::AutoMode;

        let (_root, main, _dir) = forked();
        let parked = name("paused");
        let waiting = name("awaiting");
        let done = name("done");
        for id in [&parked, &waiting, &done] {
            ensure(&main, id).unwrap();
        }
        park_thread(&main, &parked, Vec::new).unwrap();
        let mut waiting_meta = read_meta(&thread_dir(&main, &waiting)).unwrap();
        waiting_meta.auto = Some(AutoMode::Merge);
        waiting_meta.closed = true;
        write_meta(&thread_dir(&main, &waiting), &waiting_meta).unwrap();
        Store::new(thread_dir(&main, &done))
            .append(ralph_core::chat_memory::Role::User, "finished")
            .unwrap();
        view_thread(&main, &done, Vec::new).unwrap();

        let highlighter = Highlighter::new();
        let theme = MarkdownTheme::default();
        let display = Display {
            ctx: RenderContext::new(&highlighter, false),
            theme: &theme,
            color: false,
            ui: UiColors::default(),
        };
        let listed = rows(&main, &ListProbe::idle(&|_| 0)).unwrap();

        let active = listing(&listed, &display, 200, "no threads", false);
        assert!(active.contains("| auth |"), "{active}");
        assert!(active.contains("| paused |"), "{active}");
        assert!(active.contains("| awaiting |"), "{active}");
        assert!(!active.contains("| done |"), "{active}");

        let merged = listing(&listed, &display, 200, "no merged threads", true);
        assert!(!merged.contains("| auth |"), "{merged}");
        assert!(!merged.contains("| paused |"), "{merged}");
        assert!(!merged.contains("| awaiting |"), "{merged}");
        assert!(merged.contains("| done |"), "{merged}");
    }

    #[test]
    fn probe_serve_reads_live_reply_and_falls_back_on_error() {
        use ralph_server::chat::serve_proto::hello_reply;
        use std::os::unix::net::UnixListener;

        let dir = tempfile::tempdir().unwrap();
        let ok_sock = dir.path().join("ok.sock");
        let ok_listener = UnixListener::bind(&ok_sock).unwrap();
        let t1 = name("t1");
        let t2 = name("t2");
        let (t1_s, t2_s) = (t1.clone(), t2.clone());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = ok_listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            stream
                .write_all(encode_frame(1, &hello_reply(VERSION)).as_bytes())
                .unwrap();
            line.clear();
            reader.read_line(&mut line).unwrap();
            stream
                .write_all(
                    encode_frame(
                        0,
                        &ServerMsg::Notice {
                            text: "push".into(),
                        },
                    )
                    .as_bytes(),
                )
                .unwrap();
            let reply = ServerMsg::ThreadLive {
                open: vec![t1_s.clone(), t2_s],
                busy: vec![t1_s.clone()],
                attached: vec![t1_s],
            };
            stream
                .write_all(encode_frame(2, &reply).as_bytes())
                .unwrap();
        });
        let got = probe_serve(&ok_sock).unwrap();
        server.join().unwrap();
        assert_eq!(got.open, BTreeSet::from([t1.clone(), t2]));
        assert_eq!(got.busy, BTreeSet::from([t1.clone()]));
        assert_eq!(got.attached, BTreeSet::from([t1]));

        let old_sock = dir.path().join("old.sock");
        let old_listener = UnixListener::bind(&old_sock).unwrap();
        let older = std::thread::spawn(move || {
            let (mut stream, _) = old_listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            stream
                .write_all(encode_frame(1, &hello_reply(VERSION)).as_bytes())
                .unwrap();
            line.clear();
            reader.read_line(&mut line).unwrap();
            let err = ServerMsg::Error {
                message: "unknown variant `thread_live`".into(),
            };
            stream.write_all(encode_frame(2, &err).as_bytes()).unwrap();
        });
        assert_eq!(probe_serve(&old_sock), None);
        older.join().unwrap();
        assert_eq!(probe_serve(&dir.path().join("missing.sock")), None);
    }

    #[test]
    fn probe_live_uses_lock_and_pending_turn_when_unserved_and_ignores_lock_when_served() {
        use ralph_core::chat_memory::Trigger;

        let (_root, main, dir) = forked();
        let auth = name("auth");
        let store = Store::new(dir.clone());
        assert_eq!(probe_live(&main, None, &auth), ThreadLive::Idle);
        // Stale pending_turn without CHAT claim stays Idle.
        store.set_pending_turn(Trigger::User).unwrap();
        assert_eq!(probe_live(&main, None, &auth), ThreadLive::Idle);
        let held = store.claim_chat().unwrap().unwrap();
        assert_eq!(probe_live(&main, None, &auth), ThreadLive::Attached);
        store.set_pending_turn(Trigger::User).unwrap();
        assert_eq!(probe_live(&main, None, &auth), ThreadLive::Busy);
        // When serve owns the session with no client attached, CHAT lock does not mark Attached.
        let served = ServeLive {
            open: BTreeSet::from([auth.clone()]),
            busy: BTreeSet::new(),
            attached: BTreeSet::new(),
        };
        assert_eq!(probe_live(&main, Some(&served), &auth), ThreadLive::Idle);
        drop(held);
    }

    #[test]
    fn probe_serve_falls_back_cleanly_on_version_mismatch() {
        use std::os::unix::net::UnixListener;

        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("serve.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let older = VERSION.saturating_sub(1);
        let serve = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            let _ = BufReader::new(&stream).read_line(&mut line);
            let reply = serde_json::json!({
                "v": older,
                "id": 0,
                "body": { "type": "error", "message": "mismatch" }
            });
            let _ = writeln!(stream, "{reply}");
        });
        assert_eq!(probe_serve(&sock), None);
        serve.join().unwrap();
    }
}
