use super::super::hold::converse;
use super::super::idle::{lock, Wire};
use super::super::tests::{at, pair_session};
use super::super::Loss;
use super::*;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_thread::ThreadRef;
use ralph_core::turn_event::{TurnEvent, TurnSink};
use ralph_server::chat::serve_proto::{
    decode_frame, encode_frame, ClientMsg, ServerMsg, ThreadCmd,
};
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Person {
    says: Option<&'static str>,
    asked: Vec<String>,
}

impl Ask for Person {
    fn answer(&mut self, prompt: &str) -> Option<String> {
        self.asked.push(prompt.to_string());
        self.says.map(str::to_string)
    }

    fn edit(&mut self, _path: &Path) -> io::Result<()> {
        Ok(())
    }
}

struct Typed {
    asked: Vec<String>,
    sent: Vec<ClientMsg>,
}

fn done() -> ServerMsg {
    ServerMsg::Done {
        message: "done".into(),
    }
}

fn typed(line: &str, says: Option<&'static str>) -> Typed {
    typed_on(
        pair_session(Duration::from_secs(5)),
        &[done(), ServerMsg::TurnDone],
        line,
        says,
    )
}

fn typed_after_a_fallback(line: &str) -> Typed {
    let (session, server) = pair_session(Duration::from_secs(5));
    *session.attached.borrow_mut() = ThreadRef::parse("side").ok();
    lock(&session.stream).thread_unsure = true;
    let refused = ServerMsg::Error {
        message: "no thread side".into(),
    };
    typed_on(
        (session, server),
        &[refused, done(), done()],
        line,
        Some("y"),
    )
}

fn typed_on(
    (session, mut server): (RemoteSession, UnixStream),
    replies: &[ServerMsg],
    line: &str,
    says: Option<&'static str>,
) -> Typed {
    for msg in replies {
        server.write_all(encode_frame(1, msg).as_bytes()).unwrap();
    }
    server.shutdown(Shutdown::Write).unwrap();
    let mut person = Person {
        says,
        asked: Vec::new(),
    };
    let _ = handle_line(&session, line, &mut person);
    while let Ok(Some(_)) = session.read_frame_with(None, || false) {}
    drop(session);
    let mut frames = String::new();
    server.read_to_string(&mut frames).unwrap();
    Typed {
        asked: person.asked,
        sent: frames
            .lines()
            .map(|frame| decode_frame::<ClientMsg>(frame).unwrap().body)
            .collect(),
    }
}

fn lines_that_send<'a>(lines: &[&'a str]) -> Vec<&'a str> {
    lines
        .iter()
        .copied()
        .filter(|line| !typed(line, None).sent.is_empty())
        .collect()
}

fn fix() -> ThreadRef {
    ThreadRef::parse("fix").unwrap()
}

const NOT_YES: [Option<&str>; 5] = [Some("n"), Some(""), Some("maybe"), Some("yy"), None];

fn sends_only_on_yes(line: &str, cmd: ThreadCmd) {
    for says in NOT_YES {
        let typed = typed(line, says);
        assert_eq!(typed.sent, [], "{line} answered {says:?}");
        assert_eq!(typed.asked.len(), 1, "{line} answered {says:?}");
    }
    let yes = typed(line, Some("y"));
    assert_eq!(yes.sent, [ClientMsg::Thread(cmd)]);
    assert_eq!(yes.asked.len(), 1);
}

#[test]
fn drop_over_connect_sends_nothing_until_the_person_says_yes() {
    for line in ["/thread drop fix", "  /thread  drop  \"fix\" "] {
        sends_only_on_yes(
            line,
            ThreadCmd::Drop {
                name: fix(),
                consent: Consent::Yes,
            },
        );
    }
}

#[test]
fn merge_over_connect_sends_nothing_until_the_person_says_yes() {
    let merge = ThreadCmd::Merge {
        name: fix(),
        view: false,
        consent: Consent::Yes,
    };
    sends_only_on_yes("/thread merge fix", merge);
}

#[test]
fn drop_and_merge_after_a_fallback_to_main_ask_nothing_and_are_not_sent() {
    let side = ThreadRef::parse("side").unwrap();
    for line in ["/thread drop side", "/thread merge side"] {
        let typed = typed_after_a_fallback(line);
        assert_eq!(typed.asked, Vec::<String>::new(), "{line}");
        assert_eq!(
            typed.sent,
            [
                ClientMsg::Thread(ThreadCmd::Switch { name: side.clone() }),
                ClientMsg::Thread(ThreadCmd::Main),
            ],
            "{line}"
        );
    }
}

#[test]
fn a_merge_preview_asks_nothing() {
    for line in ["/thread merge fix --view", "/thread merge fix --rebase"] {
        let typed = typed(line, None);
        let preview = ThreadCmd::Merge {
            name: fix(),
            view: true,
            consent: Consent::No,
        };
        assert_eq!(typed.asked, Vec::<String>::new(), "{line}");
        assert_eq!(typed.sent, [ClientMsg::Thread(preview)], "{line}");
    }
}

fn texts(typed: &Typed) -> Vec<&str> {
    typed
        .sent
        .iter()
        .filter_map(|msg| match msg {
            ClientMsg::Send { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn counting_cell(ran: &Path) -> String {
    format!(
        "look\n```!sh\necho x >> '{0}'\nprintf 'run%s' $(wc -l < '{0}')\n```",
        ran.display()
    )
}

#[test]
fn a_shell_cell_runs_on_the_client_and_its_output_goes_in_the_message() {
    let dir = tempfile::tempdir().unwrap();
    let typed = typed(&counting_cell(&dir.path().join("ran")), None);
    let [text] = texts(&typed)[..] else {
        panic!("sent: {:?}", typed.sent);
    };
    assert!(text.contains("look") && text.contains("run1"), "{text}");
}

#[test]
fn a_shell_cell_is_not_run_again_when_the_message_is_resent() {
    let dir = tempfile::tempdir().unwrap();
    let line = counting_cell(&dir.path().join("ran"));
    let session = ended_session();
    let loss = unattended(&session, &line)
        .err()
        .and_then(|error| error.downcast_ref::<Loss>().copied());
    let (client, server) = UnixStream::pair().unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    lock(&session.stream).replace(Wire::new(client));
    let typed = typed_on((session, server), &[ServerMsg::TurnDone], &line, None);
    let sent = texts(&typed);
    assert_eq!(sent.len(), 1, "after {loss:?} sent: {sent:?}");
    assert!(matches!(loss, Some(Loss::Unsent)), "{loss:?}");
    assert!(sent[0].contains("run1"), "{sent:?}");
}

#[test]
fn a_shell_cell_typed_for_a_lost_thread_neither_runs_nor_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    let ran = dir.path().join("ran");
    let typed = typed_after_a_fallback(&counting_cell(&ran));
    assert_eq!((texts(&typed), ran.exists()), (Vec::new(), false));
}

#[test]
fn a_cell_that_cannot_run_is_put_back_on_the_prompt_and_not_sent() {
    let line = "```!no-such-runtime\nx\n```";
    let (session, server) = pair_session(Duration::from_secs(5));
    let ended = unattended(&session, line).ok();
    assert_eq!(session.prefill.take().as_deref(), Some(line), "{ended:?}");
    drop(session);
    let mut server = server;
    let mut frames = String::new();
    server.read_to_string(&mut frames).unwrap();
    assert_eq!(frames, "");
}

#[test]
fn remote_merge_prompt_resolves_thread_label_without_local_store() {
    use std::io::BufRead;
    use std::os::unix::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("serve.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let seen = Arc::new(Mutex::new(Vec::<ClientMsg>::new()));
    let seen_server = Arc::clone(&seen);
    let server = std::thread::spawn(move || {
        let (mut conn, _) = listener.accept().unwrap();
        let mut reader = std::io::BufReader::new(conn.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        conn.write_all(
            encode_frame(
                1,
                &ralph_server::chat::serve_proto::hello_reply(
                    ralph_server::chat::serve_proto::VERSION,
                ),
            )
            .as_bytes(),
        )
        .unwrap();
        line.clear();
        reader.read_line(&mut line).unwrap();
        let frame = decode_frame::<ClientMsg>(line.trim_end()).unwrap();
        seen_server.lock().unwrap().push(frame.body);
        let rows = vec![ralph_core::chat_thread_id::ThreadRow {
            id: ralph_core::chat_thread::ThreadId::parse("t1").unwrap(),
            label: ralph_core::chat_thread::ThreadLabel::parse("bugfix").unwrap(),
            state: ralph_core::chat_thread::RowState::Open,
        }];
        conn.write_all(encode_frame(frame.id, &ServerMsg::Threads { rows }).as_bytes())
            .unwrap();
    });
    let (mut session, _pair) = pair_session(Duration::from_secs(2));
    session.target = at(&socket);
    let resolved = merge_named(&session, &ThreadRef::parse("t1").unwrap());
    server.join().unwrap();
    let sent = seen.lock().unwrap().clone();
    assert!(
        !sent
            .iter()
            .any(|msg| matches!(msg, ClientMsg::Store { .. })),
        "merge_named must not send ClientMsg::Store; sent: {sent:?}"
    );
    assert_eq!(resolved, "bugfix (t1)");
}

#[test]
fn the_commands_of_the_client_use_dedicated_frames_not_store() {
    let store = ThreadRef::parse("side").ok();
    let (session, server) = pair_session(Duration::from_secs(5));
    *session.attached.borrow_mut() = store.clone();
    let typed = typed_on(
        (session, server),
        &[ServerMsg::DiffDone {
            note: None,
            empty: true,
        }],
        "/diff now",
        None,
    );
    assert_eq!(
        typed.sent,
        [ClientMsg::Diff {
            thread: store.clone(),
            target: ralph_core::diff_command::DiffTarget::Now(Vec::new()),
        }]
    );

    let (session, server) = pair_session(Duration::from_secs(5));
    *session.attached.borrow_mut() = store.clone();
    let typed = typed_on(
        (session, server),
        &[ServerMsg::Error {
            message: "missing".into(),
        }],
        "/view no-such-file.md",
        None,
    );
    assert_eq!(
        typed.sent,
        [ClientMsg::View {
            thread: store,
            path: ralph_core::chat_view::ViewPath::parse("no-such-file.md").unwrap(),
        }]
    );
}

const HOLD: [&str; 4] = ["/hold", " /hold a", "/hold a b", "/hold on, check it"];

#[test]
fn tty_hold_requests_progress() {
    let (mut session, server) = pair_session(Duration::from_secs(5));
    session.stdout_is_tty = true;
    let typed = typed_on((session, server), &[ServerMsg::TurnDone], "/hold", None);
    assert!(matches!(
        &typed.sent[..],
        [ClientMsg::Hold { progress: true, .. }]
    ));
}

#[test]
fn snapshots_and_pushes_do_not_change_the_hold_request() {
    let (mut session, server) = pair_session(Duration::from_secs(5));
    session.stdout_is_tty = true;
    let worker = ralph_core::chat_hold_progress::HoldProgress {
        id: ralph_core::worker::WorkerId::parse("W1").unwrap(),
        harness: ralph_core::worker::HarnessId::Codex,
        model: ralph_core::worker::parse_display_model("gpt-6"),
        activity: None,
        rebase: None,
        commits: None,
        status: None,
    };
    let typed = typed_on(
        (session, server),
        &[
            ServerMsg::HoldProgress {
                workers: vec![worker],
            },
            ServerMsg::Notice {
                text: "notice".into(),
            },
            ServerMsg::HoldProgress { workers: vec![] },
            ServerMsg::TurnDone,
        ],
        "/hold",
        None,
    );
    assert!(matches!(
        &typed.sent[..],
        [ClientMsg::Hold { progress: true, .. }]
    ));
}

#[test]
fn a_hold_line_is_never_sent_as_a_message() {
    for line in HOLD {
        let (session, server) = pair_session(Duration::from_secs(5));
        *session.attached.borrow_mut() = Some(fix());
        let request = ClientMsg::Hold {
            progress: false,
            thread: Some(fix()),
            line: line.into(),
        };
        let typed = typed_on((session, server), &[ServerMsg::TurnDone], line, None);
        assert_eq!(typed.sent, [request], "{line:?}");
    }
}

fn conversed(mut replies: Vec<ServerMsg>, line: &str) -> (Option<String>, Vec<ClientMsg>) {
    let (session, mut server) = pair_session(Duration::from_secs(5));
    replies.push(ServerMsg::TurnDone);
    for msg in &replies {
        server.write_all(encode_frame(1, msg).as_bytes()).unwrap();
    }
    assert!(converse(&session, line.to_string()).is_ok());
    let draft = session.prefill.take();
    drop(session);
    let mut frames = String::new();
    server.read_to_string(&mut frames).unwrap();
    let sent = frames
        .lines()
        .map(|frame| decode_frame::<ClientMsg>(frame).unwrap().body)
        .collect();
    (draft, sent)
}

#[test]
fn a_suggested_hold_starts_by_itself_only_when_serve_asks_for_it() {
    let line = "/hold w1".to_string();
    let auto = ServerMsg::Hold { line: line.clone() };
    let hold = ClientMsg::Hold {
        progress: false,
        thread: None,
        line: line.clone(),
    };
    let (_, sent) = conversed(vec![auto, ServerMsg::TurnDone], "hello");
    assert_eq!(sent[1..], [hold]);
    let (filled, sent) = conversed(vec![ServerMsg::Prefill { line: line.clone() }], "hello");
    assert_eq!((filled, sent.len()), (Some(line), 1));
}

#[test]
fn a_cancelled_message_comes_back_as_the_draft() {
    let (draft, _) = conversed(vec![ServerMsg::Unanswered], "fix the bug");
    assert_eq!(draft.as_deref(), Some("fix the bug"));
    assert_eq!(conversed(vec![], "fix the bug").0, None);
    assert_eq!(conversed(vec![ServerMsg::Unanswered], "/inbox").0, None);
}

#[test]
fn a_suggested_hold_is_dropped_with_the_connection() {
    let (session, mut server) = pair_session(Duration::from_secs(5));
    let auto = ServerMsg::Hold {
        line: "/hold w1".into(),
    };
    server.write_all(encode_frame(1, &auto).as_bytes()).unwrap();
    server.shutdown(Shutdown::Write).unwrap();
    assert!(unattended(&session, "hello").is_err());
    assert_eq!(session.auto_hold.take(), None);
}

#[test]
fn a_malformed_workers_command_over_connect_is_not_sent_to_the_model() {
    let lines = [
        "/workers a b",
        " /workers  a  b ",
        "/workers costs bogus",
        "/workers costs model today more",
    ];
    assert_eq!(lines_that_send(&lines), Vec::<&str>::new());
}

#[test]
fn a_message_that_holds_no_cell_and_no_hold_is_still_sent() {
    let lines = [
        "hello",
        "!",
        "wow!",
        "```sh\nls\n```",
        "/holding a b",
        "/workersheet a b",
    ];
    assert_eq!(lines_that_send(&lines), lines);
}

#[test]
fn a_refused_line_sends_nothing_and_returns_the_fix() {
    assert_eq!(
        conversed(Vec::new(), "/threads ls"),
        (Some("/thread ls".to_string()), Vec::new())
    );
}

#[test]
fn the_question_says_what_a_yes_does() {
    let asked = |line| typed(line, Some("n")).asked;
    assert_eq!(
        asked("/thread drop fix"),
        ["Drop thread fix? This deletes its folder and cannot be undone. [y/n] "]
    );
    assert_eq!(
        asked("/thread merge fix"),
        [settle_ask("fix", AutoMode::Merge)]
    );
}

#[test]
fn a_refused_line_is_named_in_the_refusal() {
    assert_eq!(not_served(" !ls\n"), "!ls is not served over --connect");
}

const COMMANDS: [&str; 17] = [
    "/thread ls",
    "/stage add owed x",
    "/stage done s1",
    "/stage edit s1 y",
    "/inbox list",
    "/inbox drop 1",
    "/inbox bogus words",
    "/watch stop w1",
    "/schedule cancel t1",
    "/read #1",
    "/rules",
    "/rules bogus",
    "/workers",
    "/workers w1",
    "/workers costs model today",
    "/config",
    "@w1 hi",
];

#[test]
fn a_command_over_connect_is_sent_as_typed_for_the_attached_thread() {
    for line in COMMANDS {
        let (session, server) = pair_session(Duration::from_millis(20));
        *session.attached.borrow_mut() = Some(fix());
        let typed = typed_on((session, server), &[], line, None);
        let [ClientMsg::Command {
            thread, line: sent, ..
        }] = &typed.sent[..]
        else {
            panic!("{line} sent {:?}", typed.sent);
        };
        assert_eq!((thread, sent.as_str()), (&Some(fix()), line));
    }
}

#[test]
fn a_command_typed_for_a_lost_thread_is_not_sent() {
    let side = ThreadRef::parse("side").unwrap();
    for line in COMMANDS {
        assert_eq!(
            typed_after_a_fallback(line).sent,
            [
                ClientMsg::Thread(ThreadCmd::Switch { name: side.clone() }),
                ClientMsg::Thread(ThreadCmd::Main),
            ],
            "{line}"
        );
    }
}

fn unattended(session: &RemoteSession, line: &str) -> Result<Flow, Box<dyn Error>> {
    let mut person = Person {
        says: None,
        asked: Vec::new(),
    };
    handle_line(session, line, &mut person)
}

fn ended_session() -> RemoteSession {
    let (session, server) = pair_session(Duration::from_millis(20));
    server.shutdown(Shutdown::Write).unwrap();
    lock(&session.stream).drain_idle();
    session
}

fn before_the_write(line: &str) -> Result<Flow, Box<dyn Error>> {
    unattended(&ended_session(), line)
}

fn during_the_write(line: &str) -> Result<Flow, Box<dyn Error>> {
    let (session, mut server) = pair_session(Duration::from_secs(5));
    let reader = std::thread::spawn(move || {
        let _ = server.read_exact(&mut [0; 8]);
        let _ = server.shutdown(Shutdown::Both);
    });
    let ended = unattended(&session, line);
    drop(session);
    reader.join().unwrap();
    ended
}

fn after_the_write(line: &str) -> Result<Flow, Box<dyn Error>> {
    let (session, server) = pair_session(Duration::from_millis(20));
    server.shutdown(Shutdown::Write).unwrap();
    unattended(&session, line)
}

#[test]
fn a_command_whose_connection_drops_is_never_sent_again() {
    for line in ["/stage add owed x", "@w1 hi"] {
        let long = format!("{line} {}", "x".repeat(1 << 20));
        for (when, ended) in [
            ("before", before_the_write(line)),
            ("during", during_the_write(&long)),
            ("after", after_the_write(line)),
        ] {
            let loss = ended
                .err()
                .and_then(|error| error.downcast_ref::<Loss>().copied());
            assert!(
                matches!(loss, Some(Loss::Unanswered)),
                "{line} {when} {loss:?}"
            );
        }
    }
}

const INBOX: [&str; 5] = ["/inbox", "/inbox next", " /inbox 2", "", "  "];

#[test]
fn an_inbox_line_is_sent_as_typed_for_the_attached_thread() {
    for line in INBOX {
        let (session, server) = pair_session(Duration::from_secs(5));
        *session.attached.borrow_mut() = Some(fix());
        let request = ClientMsg::Inbox {
            thread: Some(fix()),
            line: line.into(),
        };
        let typed = typed_on((session, server), &[ServerMsg::TurnDone], line, None);
        assert_eq!(typed.sent, [request], "{line:?}");
    }
}

#[test]
fn an_inbox_request_or_a_hold_is_never_sent_again_after_a_lost_connection() {
    for line in INBOX.into_iter().chain(HOLD) {
        let returning = ended_session();
        *returning.attached.borrow_mut() = Some(fix());
        lock(&returning.stream).thread_unsure = true;
        let long = format!("{line}{}", " ".repeat(1 << 20));
        for (when, ended) in [
            ("before", before_the_write(line)),
            (
                "on the way back to the thread",
                unattended(&returning, line),
            ),
            ("during", during_the_write(&long)),
            ("after", after_the_write(line)),
        ] {
            let loss = ended
                .err()
                .and_then(|error| error.downcast_ref::<Loss>().copied());
            assert!(
                matches!(loss, Some(Loss::Unanswered)),
                "{line:?} {when} {loss:?}"
            );
        }
    }
}

#[test]
fn an_inbox_request_or_a_hold_for_a_lost_thread_does_not_reach_main() {
    let side = ThreadRef::parse("side").unwrap();
    for line in INBOX.into_iter().chain(HOLD) {
        assert_eq!(
            typed_after_a_fallback(line).sent,
            [
                ClientMsg::Thread(ThreadCmd::Switch { name: side.clone() }),
                ClientMsg::Thread(ThreadCmd::Main),
            ],
            "{line:?}"
        );
    }
}

#[derive(Clone, Default)]
struct Recording(Arc<Mutex<Vec<TurnEvent>>>);

impl TurnSink for Recording {
    fn emit(&self, event: TurnEvent) {
        self.0.lock().unwrap().push(event);
    }
}

#[test]
fn a_lost_connection_stops_the_spinner() {
    let (mut session, server) = pair_session(Duration::from_secs(5));
    let seen = Recording::default();
    session.sink = Box::new(seen.clone());
    server.shutdown(Shutdown::Write).unwrap();
    let lost = session.exchange(&ClientMsg::Standing, &CancelToken::default());
    assert!(lost.is_err());
    assert!(
        matches!(seen.0.lock().unwrap().as_slice(), [TurnEvent::Idle]),
        "the sink got no idle event"
    );
}

fn switch_to_fix() -> ClientMsg {
    ClientMsg::Thread(ThreadCmd::Switch { name: fix() })
}

#[test]
fn a_switch_asks_to_watch_the_thread() {
    let watch = ClientMsg::Watch {
        thread: None,
        mode: ralph_server::chat::serve_proto::WatchMode::Observe,
    };
    assert_eq!(
        typed("/thread switch fix", None).sent,
        [switch_to_fix(), watch]
    );
}

#[test]
fn a_refused_switch_does_not_watch() {
    let refused = ServerMsg::Error {
        message: "no thread fix".into(),
    };
    let session = pair_session(Duration::from_secs(5));
    let typed = typed_on(session, &[refused], "/thread switch fix", None);
    assert_eq!(typed.sent, [switch_to_fix()]);
}

#[test]
fn connected_web_only_requests_attached_store() {
    let root = tempfile::tempdir().unwrap();
    let session = pair_session(Duration::from_secs(5));
    *session.0.attached.borrow_mut() = Some(fix());
    let result = typed_on(
        session,
        &[ServerMsg::Store {
            path: root.path().to_path_buf(),
        }],
        "/web",
        None,
    );
    assert_eq!(
        result.sent,
        [ClientMsg::Store {
            thread: Some(fix())
        }]
    );
    let mut flagged_session = pair_session(Duration::from_secs(5));
    flagged_session.0.stdout_is_tty = false;
    let flagged = typed_on(
        flagged_session,
        &[ServerMsg::Store {
            path: root.path().to_path_buf(),
        }],
        "/web --tailscale",
        None,
    );
    assert_eq!(flagged.sent, [ClientMsg::Store { thread: None }]);
    for line in ["/web stop", "/web nonsense", "/web --lan"] {
        assert!(typed(line, None).sent.is_empty());
    }
}

#[test]
fn web_survives_same_root_and_stops_on_mismatch() {
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let thread = root.path().join("threads/side");
    std::fs::write(root.path().join("config.toml"), "[web]\nport = 0\n").unwrap();
    std::fs::create_dir_all(&thread).unwrap();
    std::fs::write(thread.join("thread.json"), r#"{"base":0,"created":"t"}"#).unwrap();
    let (session, mut server) = pair_session(Duration::from_secs(5));
    let show = ralph_core::chat_status::WebCommand::Show(Default::default());
    let mut links = Vec::new();
    *session.attached.borrow_mut() = Some(fix());
    server
        .write_all(encode_frame(1, &ServerMsg::Store { path: thread }).as_bytes())
        .unwrap();
    local::web_to(&session, show, true, &mut links).unwrap();
    assert!(session.web.borrow().active());
    server
        .write_all(encode_frame(2, &done()).as_bytes())
        .unwrap();
    server
        .write_all(
            encode_frame(
                3,
                &ServerMsg::Store {
                    path: root.path().to_path_buf(),
                },
            )
            .as_bytes(),
        )
        .unwrap();
    session.thread(ThreadCmd::Main).unwrap();
    assert!(session.web.borrow().active());
    server
        .write_all(
            encode_frame(
                4,
                &ServerMsg::Store {
                    path: root.path().to_path_buf(),
                },
            )
            .as_bytes(),
        )
        .unwrap();
    session.reattach(|| false).unwrap();
    assert!(session.web.borrow().active());
    server
        .write_all(
            encode_frame(
                5,
                &ServerMsg::Store {
                    path: root.path().to_path_buf(),
                },
            )
            .as_bytes(),
        )
        .unwrap();
    let mut same = Vec::new();
    local::web_to(&session, show, true, &mut same).unwrap();
    assert!(links == same);
    assert!(session.web.borrow().active());
    server
        .write_all(
            encode_frame(
                2,
                &ServerMsg::Store {
                    path: other.path().to_path_buf(),
                },
            )
            .as_bytes(),
        )
        .unwrap();
    local::served_store(&session).unwrap();
    assert!(!session.web.borrow().active());
    drop(session);
    let mut frames = String::new();
    server.read_to_string(&mut frames).unwrap();
    let link = std::str::from_utf8(&links).unwrap().trim();
    let token = link.split_once("token=").unwrap().1;
    assert!(!frames.contains(token));
}

#[test]
fn web_survives_lost_store_refresh() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("config.toml"), "[web]\nport = 0\n").unwrap();
    let (session, server) = pair_session(Duration::from_secs(5));
    let show = ralph_core::chat_status::WebCommand::Show(Default::default());
    session
        .web
        .borrow_mut()
        .command(show, (root.path(), None), true, &mut Vec::new())
        .unwrap();
    assert!(session.web.borrow().active());
    server.shutdown(Shutdown::Write).unwrap();
    session.refresh_web();
    assert!(session.web.borrow().active());
}

#[test]
fn command_uses_client_links_and_defaults_visible() -> Result<(), Box<dyn std::error::Error>> {
    use ralph_core::program_status::MarkdownLinks;
    let mut legacy = None;
    for links in [MarkdownLinks::Visible, MarkdownLinks::Rex] {
        let request = ClientMsg::Command {
            thread: None,
            line: "/workers".to_string(),
            width: 40,
            links,
        };
        let frame = encode_frame(1, &request);
        let decoded = decode_frame::<ClientMsg>(&frame).map_err(io::Error::other)?;
        assert_eq!(decoded.body, request);
        if links == MarkdownLinks::Rex {
            let mut value: serde_json::Value = serde_json::from_str(&frame)?;
            if let Some(body) = value
                .get_mut("body")
                .and_then(serde_json::Value::as_object_mut)
            {
                body.remove("links");
            }
            legacy = Some(serde_json::to_string(&value)?);
        }
    }
    let frame = legacy.ok_or_else(|| io::Error::other("missing legacy frame"))?;
    let decoded = decode_frame::<ClientMsg>(&frame).map_err(io::Error::other)?;
    assert!(matches!(
        decoded.body,
        ClientMsg::Command {
            links: MarkdownLinks::Visible,
            ..
        }
    ));
    let screen = ralph_server::chat::serve_proto::WireScreen {
        styled: "\x1b]8;;https://a\x1b\\link\x1b]8;;\x1b\\".to_string(),
        text: "link".to_string(),
        title: None,
    };
    for tty in [true, false] {
        let (mut session, mut server) = pair_session(Duration::from_secs(5));
        session.stdout_is_tty = tty;
        server.write_all(encode_frame(1, &ServerMsg::Screen(screen.clone())).as_bytes())?;
        assert_eq!(
            session.command("/workers", 40)?.as_deref(),
            Some(screen.for_terminal(tty))
        );
        drop(session);
        let mut sent = String::new();
        server.read_to_string(&mut sent)?;
        let decoded = decode_frame::<ClientMsg>(&sent).map_err(io::Error::other)?;
        assert_eq!(
            decoded.body,
            ClientMsg::Command {
                thread: None,
                line: "/workers".to_string(),
                width: 40,
                links: crate::render::stdout_links(tty),
            }
        );
    }
    Ok(())
}
