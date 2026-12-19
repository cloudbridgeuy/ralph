use super::editor::sent_style;
use super::idle::lock;
use super::liveness::{reconnect, send_ping};
use super::local::colored;
use super::{
    dial, display, greet, inbox, on_frame, remote_event, show, Dialed, Loss, Push, RemoteSession,
    Report, Step,
};
use crate::ansi::{fg, BOLD, RESET};
use crate::chat::prompt::screen_columns;
use crate::chat::terminal::{poll_input, read_input, Input, PartialMode};
use crate::highlight::ThemeConfig;
use crate::signal;
use crate::turn_sink::ReplyWidth;
use crate::ui_theme::UiColors;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_pair::{
    arrival_notice, left_line, only_prompt, Arrival, ArrivalNotice, Came, Followed, PairId,
    PairRole, PairSeat, Place, ThreadFacts,
};
use ralph_core::code_frame::Columns;
use ralph_core::inbox_alert::AlertConfig;
use ralph_core::sanitize::strip_controls;
use ralph_core::serve_access::ConnectTarget;
use ralph_core::turn_event::TurnEvent;
use ralph_server::chat::port::SessionPort;
use ralph_server::chat::serve_proto::{ClientMsg, FollowMark, ServerMsg};
use ralph_server::config::AppConfig;
use ralph_server::subprocess::OutputGate;
use ralph_server::warn::warn_if_err;
use std::error::Error;
use std::sync::Arc;
use std::time::Instant;

const CTRL_D: u8 = 0x04;

#[derive(Debug, PartialEq)]
enum Shown {
    Line(String),
    Arrived(Place, Option<ThreadFacts>),
    Sent(String),
    Render(TurnEvent),
    TurnEnd,
    Notice(Push),
    Report(Report),
    Refused(String),
    FollowEnd(String),
    Nothing,
}

fn shown(ui: Option<&UiColors>, msg: ServerMsg) -> Shown {
    match msg {
        ServerMsg::Following { thread, facts } => Shown::Arrived(Place::of(thread), facts),
        ServerMsg::Watching { sent, .. } => Shown::Sent(strip_controls(&sent).to_string()),
        ServerMsg::Done { message } => Shown::FollowEnd(message),
        msg => match on_frame(msg) {
            Step::Render(event) => Shown::Render(event),
            Step::Finished => Shown::TurnEnd,
            Step::Screen(screen) => Shown::Line(screen.for_terminal(ui.is_some()).to_string()),
            Step::Failed(message) => Shown::Refused(message),
            Step::Push(push) => Shown::Notice(push),
            Step::Report(report) => Shown::Report(report),
            Step::Prefill(_)
            | Step::Hold(_)
            | Step::Unanswered
            | Step::ChatAsk(_)
            | Step::Question(_)
            | Step::Edit { .. }
            | Step::Ignored => Shown::Nothing,
        },
    }
}

fn painted(notice: &ArrivalNotice, ui: Option<&UiColors>) -> String {
    let Some(ui) = ui else {
        return notice.plain();
    };
    let ink = |color, bold: &'static str| {
        move |text: &str| format!("{bold}{}{text}{RESET}", fg(Some(color)))
    };
    notice.styled(ink(ui.ask_header, BOLD), ink(ui.rule, ""))
}

fn marked(mark: Option<FollowMark>, msg: &ServerMsg) -> Option<FollowMark> {
    match msg {
        ServerMsg::Watching { turn, .. } => turn.map(|turn| FollowMark {
            turn,
            frames: 0,
            done: false,
        }),
        ServerMsg::Following { .. }
        | ServerMsg::Push { .. }
        | ServerMsg::Done { .. }
        | ServerMsg::Heartbeat { .. }
        | ServerMsg::Pong { .. }
        | ServerMsg::Pairs { .. }
        | ServerMsg::Screen(_)
        | ServerMsg::Status { .. } => mark,
        ServerMsg::TurnDone | ServerMsg::Error { .. } => {
            mark.map(|mark| FollowMark { done: true, ..mark })
        }
        _ => mark.map(|mark| FollowMark {
            frames: mark.frames + 1,
            ..mark
        }),
    }
}

fn claim(
    remote: &RemoteSession,
    id: &PairId,
    stop: impl Fn() -> bool,
) -> Result<Option<()>, Box<dyn Error>> {
    let seat = PairSeat {
        id: id.clone(),
        role: PairRole::Output,
    };
    let claim = ClientMsg::Claim {
        seat,
        pane: remote.pane,
    };
    match remote.ask_until(&claim, stop)? {
        None => Ok(None),
        Some(ServerMsg::Error { message }) => Err(message.into()),
        Some(_) => Ok(Some(())),
    }
}

fn chosen(
    remote: &RemoteSession,
    follow: Option<&PairId>,
    stop: impl Fn() -> bool,
) -> Result<Option<PairId>, Box<dyn Error>> {
    if let Some(id) = follow {
        return Ok(Some(id.clone()));
    }
    match remote.ask_until(&ClientMsg::Pairs, stop)? {
        None => Ok(None),
        Some(ServerMsg::Pairs { prompts }) => Ok(Some(only_prompt(&prompts)?)),
        Some(ServerMsg::Error { message }) => Err(message.into()),
        Some(_) => Err("ralph serve did not answer the pairs request".into()),
    }
}

fn detaches(typed: &[u8]) -> bool {
    typed.contains(&CTRL_D)
}

pub(in crate::chat) fn run(
    target: &ConnectTarget,
    config: AppConfig,
    follow: Option<&PairId>,
) -> Result<(), Box<dyn Error>> {
    warn_if_err(signal::init(), "Failed to initialize signal handler");
    let gate = Arc::new(OutputGate::new());
    let (sink, panes) = display::open(&gate, config.chat.thinking, &config.chat, target.clone())?;
    let Dialed::Up(wire) = dial(target, |stop| greet(target, stop))? else {
        return Ok(());
    };
    let alert = AlertConfig {
        sound: false,
        notification: false,
        unknown_focus: config.chat.inbox_alert_unknown_focus,
        terminal_status: None,
    };
    let mut remote = RemoteSession::greeted(target, wire, sink, alert, Vec::new());
    lock(&remote.stream).liveness = config.serve.liveness();
    remote.config = config;
    remote.shown = panes;
    let detach = CancelToken::default();
    let _armed = signal::arm(&detach);
    let _keys = PartialMode::enter();
    let stop = || signal::is_terminated() || detach.is_cancelled();
    let Some(id) = chosen(&remote, follow, stop)? else {
        return Ok(());
    };
    if claim(&remote, &id, stop)?.is_none() {
        return Ok(());
    }
    remote.write(&ClientMsg::Follow)?;
    let color = colored(remote.stdout_is_tty);
    let theme = ThemeConfig::from_config_and_env();
    let sent = sent_style(&theme, color);
    let ui = color.then(|| *theme.ui());
    let mut followed = Followed::First;
    let mut came = Came::First;
    let mut mark = None;
    let left = left_line(&id);
    let mut last_ping = Instant::now();
    loop {
        let read = remote.read_frame_with_tick(None, stop, || {
            let mut wire = lock(&remote.stream);
            if wire.liveness.ping_due(last_ping.elapsed()) {
                last_ping = Instant::now();
                let _ = send_ping(&mut wire);
            }
            drop(wire);
            match poll_input(0) {
                Input::Ready if detaches(&read_input()) => detach.cancel(),
                Input::Closed => detach.cancel(),
                Input::Ready | Input::Idle => {}
            }
        });
        let msg = match read {
            Ok(Some(msg)) => msg,
            Ok(None) => break,
            Err(error) if error.is::<Loss>() => {
                let Dialed::Up((_, missed)) = reconnect(&remote)? else {
                    break;
                };
                remote.report(&missed);
                if claim(&remote, &id, stop)?.is_none() {
                    break;
                }
                remote.write(&mark.map_or(ClientMsg::Follow, ClientMsg::Rejoin))?;
                remote.printer.line(&"reconnected");
                continue;
            }
            Err(error) => return Err(error),
        };
        mark = marked(mark, &msg);
        if matches!(&msg, ServerMsg::Notice { text } if *text == left) {
            followed = Followed::First;
            came = Came::First;
        }
        match shown(ui.as_ref(), msg) {
            Shown::Line(line) => {
                followed = Followed::Switched;
                remote.printer.line(&line);
            }
            Shown::Arrived(place, facts) => {
                followed = Followed::Switched;
                let arrival = Arrival {
                    pair: &id,
                    at: &place,
                    came: &came,
                    facts: facts.as_ref(),
                };
                let width = Columns(u16::try_from(screen_columns()).unwrap_or(u16::MAX));
                remote.printer.line(&format_args!(
                    "\n{}",
                    painted(&arrival_notice(&arrival, width), ui.as_ref())
                ));
                came = Came::From(place);
            }
            Shown::Sent(text) => {
                remote.shown.resize.begin();
                remote
                    .printer
                    .line(&format_args!("you: {}", sent.paint(&text)));
            }
            Shown::Render(event) => remote.sink.emit(remote_event(event, remote.stdout_is_tty)),
            Shown::TurnEnd => remote.sink.emit(TurnEvent::Idle),
            Shown::Notice(push) => show(&remote.alert, push),
            Shown::Report(report) => inbox::show(&remote, &report),
            Shown::Refused(message) if followed == Followed::First => {
                return Err(message.into());
            }
            Shown::Refused(message) => remote.printer.line(&message),
            Shown::FollowEnd(message) => {
                if !message.is_empty() {
                    remote.printer.line(&message);
                }
                break;
            }
            Shown::Nothing => {}
        }
    }
    remote.sink.emit(TurnEvent::Idle);
    remote.end_session();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ansi::{fg, BOLD, RESET};
    use crate::frame::strip_ansi;
    use ralph_core::chat_pair::{LastTurn, WorkerCount};
    use ralph_core::chat_thread::{ThreadId, ThreadLabel};
    use ralph_core::stream::blocks::{StreamCollector, VerboseToolsConfig};
    use ralph_server::chat::serve_proto::{AskKind, PushEvent, WireScreen};
    use ralph_server::disk_files::DiskFiles;

    fn seen(msg: ServerMsg) -> Shown {
        shown(None, msg)
    }

    #[test]
    fn an_alert_for_a_thread_is_shown_as_a_notice_that_names_the_thread() {
        let thread = ThreadId::parse("auth").unwrap();
        let alert = ServerMsg::Push {
            seq: Default::default(),
            event: PushEvent::Alert {
                thread: Some(ThreadLabel::of(&thread)),
                notice: "send-it stopped".into(),
            },
        };
        assert_eq!(
            seen(alert),
            Shown::Notice(Push {
                line: "auth: send-it stopped".into(),
                ..Push::default()
            })
        );
    }

    #[test]
    fn a_question_or_a_prefill_for_the_prompt_pane_is_not_shown() {
        let ask = ServerMsg::Ask {
            ask: AskKind::Line {
                prompt: "name?".into(),
            },
        };
        assert_eq!(seen(ask), Shown::Nothing);
        let prefill = ServerMsg::Prefill { line: "x".into() };
        assert_eq!(seen(prefill), Shown::Nothing);
    }

    fn auth() -> ThreadLabel {
        ThreadLabel::of(&ThreadId::parse("auth").unwrap())
    }

    #[test]
    fn a_switch_is_shown_as_an_arrival_with_the_place_and_facts() {
        let facts = ThreadFacts {
            last: LastTurn::Running,
            workers: WorkerCount {
                running: 1,
                blocked: 0,
            },
            unread: 2,
        };
        let following = ServerMsg::Following {
            thread: Some(auth()),
            facts: Some(facts.clone()),
        };
        assert_eq!(
            seen(following),
            Shown::Arrived(Place::Thread(auth()), Some(facts))
        );
        let main = ServerMsg::Following {
            thread: None,
            facts: None,
        };
        assert_eq!(seen(main), Shown::Arrived(Place::Main, None));
        let watching = ServerMsg::Watching {
            sent: "hi\x1b[2J".into(),
            turn: None,
        };
        assert_eq!(seen(watching), Shown::Sent("hi[2J".into()));
    }

    #[test]
    fn a_plain_notice_has_no_escape_codes_and_a_painted_one_colours_the_place() {
        let pair = PairId::parse("calm-otter").unwrap();
        let arrival = Arrival {
            pair: &pair,
            at: &Place::Thread(auth()),
            came: &Came::From(Place::Main),
            facts: None,
        };
        let notice = arrival_notice(&arrival, Columns(64));
        assert_eq!(painted(&notice, None), notice.plain());
        let ui = UiColors::default();
        let colour = painted(&notice, Some(&ui));
        assert_ne!(colour, notice.plain());
        assert_eq!(strip_ansi(&colour), notice.plain());
        let place = format!("{BOLD}{}auth{RESET}", fg(Some(ui.ask_header)));
        assert!(colour.contains(&place), "{colour:?}");
        assert!(colour.contains(&fg(Some(ui.rule))), "{colour:?}");
    }

    #[test]
    fn a_screen_is_plain_when_colour_is_off_on_a_terminal() {
        let screen = WireScreen {
            text: "No live workers.".into(),
            styled: "\x1b[1mNo live workers.\x1b[0m".into(),
        };
        assert_eq!(
            shown(None, ServerMsg::Screen(screen.clone())),
            Shown::Line("No live workers.".into())
        );
        let ui = UiColors::default();
        assert_eq!(
            shown(Some(&ui), ServerMsg::Screen(screen.clone())),
            Shown::Line(screen.styled)
        );
    }

    #[test]
    fn a_screen_shown_by_the_prompt_pane_is_printed_and_not_counted_as_a_turn_frame() {
        let screen = WireScreen {
            text: "No live workers.".into(),
            styled: "No live workers.".into(),
        };
        assert_eq!(
            seen(ServerMsg::Screen(screen.clone())),
            Shown::Line("No live workers.".into())
        );
        let mark = Some(FollowMark {
            turn: 3,
            frames: 2,
            done: false,
        });
        assert_eq!(marked(mark, &ServerMsg::Screen(screen)), mark);
    }

    #[test]
    fn a_rendered_event_keeps_its_tool_blocks_when_colour_is_off_on_a_terminal() {
        let call = serde_json::json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": "a", "name": "Bash", "input": {"command": "ls"}}
        ]}});
        let blocks = StreamCollector::new(true, VerboseToolsConfig::new())
            .process_line(&call.to_string(), &DiskFiles);
        assert!(!blocks.is_empty());
        let event = TurnEvent::Blocks(blocks.clone());
        let Shown::Render(shown) = seen(ServerMsg::Turn { event }) else {
            panic!("render")
        };
        assert_eq!(remote_event(shown, true), TurnEvent::Blocks(blocks));
    }

    #[test]
    fn only_ctrl_d_among_typed_bytes_detaches() {
        assert!(detaches(b"ab\x04"));
        assert!(!detaches(b"typed text\r"));
    }
}
