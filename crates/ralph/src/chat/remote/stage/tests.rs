use super::*;
use crate::chat::remote::tests::{pair_session, read_client};
use ralph_core::chat_stage::threads::{MergeState, MergeThread};
use ralph_core::chat_stage::view::{Fact, StageView};
use ralph_core::chat_status::{route_input, EmptySubmit, Route};
use ralph_core::chat_thread::{ThreadLabel, ThreadRef};
use ralph_server::chat::serve_proto::encode_frame;
use std::collections::BTreeSet;
use std::io::Write;
use std::time::Duration;

fn plain() -> Paint {
    Paint {
        palette: MarkdownTheme::default().palette,
        color: false,
    }
}

fn threads_view() -> StageView {
    StageView {
        thread: None,
        needs: Vec::new(),
        open: Vec::new(),
        running: vec![Fact::Threads(vec![MergeThread {
            name: ThreadLabel::parse("side").unwrap(),
            state: MergeState::Open,
        }])],
    }
}

fn ask_with(
    attached: Option<&str>,
    command: StageCommand,
    reply: ServerMsg,
) -> (ClientMsg, Option<String>) {
    let (session, mut server) = pair_session(Duration::from_secs(5));
    *session.attached.borrow_mut() = attached.map(|name| ThreadRef::parse(name).unwrap());
    let peer = std::thread::spawn(move || {
        let sent = read_client(&mut server);
        server
            .write_all(encode_frame(1, &reply).as_bytes())
            .unwrap();
        sent
    });
    let shown = session.stage(&command, "/stage", 80, &plain()).unwrap();
    (peer.join().unwrap(), shown)
}

#[test]
fn stage_and_stage_raw_ask_the_server() {
    assert_eq!(
        stage_ask(&StageCommand::Show),
        StageAsk::Frame(StageForm::View)
    );
    assert_eq!(
        stage_ask(&StageCommand::Raw),
        StageAsk::Frame(StageForm::Raw)
    );
    let raw = ServerMsg::Stage {
        reply: StageReply::Raw {
            turn_text: "Stage: empty".to_string(),
        },
    };
    let (sent, shown) = ask_with(Some("side"), StageCommand::Raw, raw);
    assert_eq!(
        sent,
        ClientMsg::Stage {
            thread: Some(ThreadRef::parse("side").unwrap()),
            form: StageForm::Raw,
        }
    );
    assert_eq!(shown.as_deref(), Some("Stage: empty"));
    let empty = ServerMsg::Stage {
        reply: StageReply::View { view: None },
    };
    let (sent, shown) = ask_with(None, StageCommand::Show, empty);
    assert_eq!(
        sent,
        ClientMsg::Stage {
            thread: None,
            form: StageForm::View,
        }
    );
    assert_eq!(shown.as_deref(), Some("Stage: empty"));
}

#[test]
fn stage_add_done_and_edit_are_not_served() {
    let (session, server) = pair_session(Duration::from_millis(20));
    drop(server);
    for line in ["/stage add owed x", "/stage done s1", "/stage edit s1 y"] {
        let Route::Stage(command) = route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new())
        else {
            panic!("not a stage route: {line}");
        };
        assert_eq!(stage_ask(&command), StageAsk::NotServed);
        let shown = session.stage(&command, line, 80, &plain()).unwrap();
        assert_eq!(shown, Some(format!("{line} is not served over --connect")));
    }
}

#[test]
fn a_stage_usage_error_needs_no_frame() {
    assert_eq!(stage_ask(&StageCommand::Usage), StageAsk::Usage);
    let (session, server) = pair_session(Duration::from_millis(20));
    drop(server);
    let shown = session
        .stage(&StageCommand::Usage, "/stage bogus", 80, &plain())
        .unwrap();
    assert_eq!(shown, Some(STAGE_USAGE.to_string()));
}

#[test]
fn a_stage_reply_prints_the_running_threads_row() {
    let reply = ServerMsg::Stage {
        reply: StageReply::View {
            view: Some(threads_view()),
        },
    };
    let (_, shown) = ask_with(None, StageCommand::Show, reply);
    let text = shown.unwrap();
    assert!(
        text.lines()
            .any(|row| row.contains("threads") && row.contains("side auto-merge open")),
        "{text:?}"
    );
}

#[test]
fn a_stage_error_reply_prints_its_message() {
    let reply = ServerMsg::Error {
        message: "no stage".to_string(),
    };
    let (_, shown) = ask_with(None, StageCommand::Show, reply);
    assert_eq!(shown.as_deref(), Some("no stage"));
}
