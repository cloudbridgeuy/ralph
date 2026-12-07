use super::super::idle::lock;
use super::super::tests::pair_session;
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

#[test]
fn a_shell_cell_over_connect_is_refused_not_sent_to_the_model() {
    let lines = [
        "!ls",
        " ! ls",
        "!!ls",
        "```!sh\nls\n```",
        "look at this\n```!shell\nls\n```\nthanks",
    ];
    assert_eq!(lines_that_send(&lines), Vec::<&str>::new());
}

#[test]
fn a_hold_on_two_workers_over_connect_is_not_sent_to_the_model() {
    let lines = ["/hold a b", " /hold  a  b  c", "/hold a", "/hold"];
    assert_eq!(lines_that_send(&lines), Vec::<&str>::new());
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
        "/workersx a b",
    ];
    assert_eq!(lines_that_send(&lines), lines);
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
        [merge_question(&fix().to_label())]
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

fn before_the_write(line: &str) -> Result<Flow, Box<dyn Error>> {
    let (session, server) = pair_session(Duration::from_millis(20));
    server.shutdown(Shutdown::Both).unwrap();
    unattended(&session, line)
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
    let long = format!("@w1 {}", "x".repeat(1 << 20));
    for line in ["/stage add owed x", "@w1 hi", &long] {
        for (when, ended) in [
            ("before", before_the_write(line)),
            ("during", during_the_write(line)),
            ("after", after_the_write(line)),
        ] {
            let loss = ended
                .err()
                .and_then(|error| error.downcast_ref::<Loss>().copied());
            assert!(
                matches!(loss, Some(Loss::Unanswered)),
                "{:.20} {when} {loss:?}",
                line
            );
        }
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
