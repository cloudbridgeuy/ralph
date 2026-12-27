use super::*;
use crate::chat::pane::{Inbound, Panel};
use crate::chat::remote::panel::PanePrinter;
use ralph_core::chat_pane::{BusyText, Event};
use std::sync::mpsc::channel;

const PLAYED: &str = "played";
const SIGN: &str = "sign: Writing tour… Ctrl-C cancels";
const CLEARED: &str = "sign cleared";

fn shown(message: Inbound) -> String {
    match message {
        Inbound::Busy(Some(text)) => format!("sign: {}", text.as_str()),
        Inbound::Busy(None) => CLEARED.into(),
        Inbound::Event(Event::Kept(text)) => text,
        _ => "other".into(),
    }
}

fn pane_log(frames: &[ServerMsg], ready: Result<(), String>) -> Vec<String> {
    let (mut session, mut server) = pair_session(Duration::from_millis(10));
    let (to, inbound) = channel();
    let (_out, from) = channel();
    session.printer = Arc::new(PanePrinter(to.clone()));
    session.typing.link = Some(Panel::for_test(to.clone(), from));
    for frame in frames {
        server.write_all(encode_frame(1, frame).as_bytes()).unwrap();
    }
    server.shutdown(Shutdown::Write).unwrap();
    let config = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
    let flow = tour_with(
        &session,
        &WorkerId::parse("w1").unwrap(),
        &CancelToken::default(),
        || ready.map(|()| ((), config.path().to_owned())),
        |_, _, _| {
            to.send(Inbound::Event(Event::Kept(PLAYED.into())))
                .map_err(|error| error.to_string())
        },
    );
    assert_eq!(flow.unwrap(), Flow::Continue);
    inbound.try_iter().map(shown).collect()
}

fn assert_cleared_before(log: &[String], closing: &str) {
    assert_eq!(log.first().map(String::as_str), Some(SIGN), "{log:#?}");
    let cleared: Vec<usize> = log
        .iter()
        .enumerate()
        .filter(|(_, line)| *line == CLEARED)
        .map(|(at, _)| at)
        .collect();
    let closed = log.iter().position(|line| line.contains(closing));
    assert_eq!(cleared.len(), 1, "{log:#?}");
    assert!(closed.is_some_and(|at| cleared[0] < at), "{log:#?}");
}

#[test]
fn finished_tour_clears_the_sign_before_playback() {
    let mut frames = vec![tour_started(false)];
    frames.extend(chunked(&tour_bundle(ralph_core::tour::BriefNotice::Used)));
    frames.push(tour_done());
    let log = pane_log(&frames, Ok(()));
    assert_cleared_before(&log, PLAYED);
    assert_cleared_before(&log, TOUR_USAGE);
}

#[test]
fn every_other_ending_clears_the_sign_before_its_notice() {
    let stopped = |ending| vec![tour_started(false), ServerMsg::TourStopped(ending)];
    let cases = [
        (
            vec![ServerMsg::TourStopped(TourEnding::CancelledBeforeWriter)],
            "Tour cancelled before the writer started.",
        ),
        (
            stopped(TourEnding::CancelledAfterWriter {
                usage: TOUR_USAGE.into(),
            }),
            "Tour cancelled. A charge may apply.",
        ),
        (
            stopped(TourEnding::Failed {
                message: "bad story".into(),
                usage: None,
            }),
            "Tour failed: bad story",
        ),
        (
            vec![ServerMsg::Error {
                message: "busy".into(),
            }],
            "Tour failed: busy",
        ),
        (vec![tour_started(false)], "Tour lost:"),
        (Vec::new(), "Tour lost:"),
    ];
    for (frames, closing) in cases {
        assert_cleared_before(&pane_log(&frames, Ok(())), closing);
    }
    let refused = pane_log(&[], Err("Neovim is missing".into()));
    assert_cleared_before(&refused, "Tour failed: Neovim is missing");
}

#[test]
fn busy_texts_name_the_merge_and_the_tour() {
    assert_eq!(
        BusyText::merging("auth (t1)").as_str(),
        "merging auth (t1)…"
    );
    assert_eq!(
        BusyText::writing_tour().as_str(),
        "Writing tour… Ctrl-C cancels"
    );
}
