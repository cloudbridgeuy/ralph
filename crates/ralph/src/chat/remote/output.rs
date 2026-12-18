use super::editor::sent_style;
use super::idle::lock;
use super::liveness::{reconnect, send_ping};
use super::local::colored;
use super::{
    dial, display, greet, inbox, on_frame, remote_event, show, Dialed, Loss, Push, RemoteSession,
    Report, Step,
};
use crate::chat::terminal::{poll_input, read_input, Input, PartialMode};
use crate::highlight::ThemeConfig;
use crate::signal;
use crate::turn_sink::ReplyWidth;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_pair::{
    following_line, left_line, only_prompt, Followed, PairId, PairRole, PairSeat,
};
use ralph_core::inbox_alert::AlertConfig;
use ralph_core::sanitize::strip_controls;
use ralph_core::turn_event::TurnEvent;
use ralph_server::chat::port::SessionPort;
use ralph_server::chat::serve_proto::{ClientMsg, FollowMark, ServerMsg};
use ralph_server::config::AppConfig;
use ralph_server::subprocess::OutputGate;
use ralph_server::warn::warn_if_err;
use std::error::Error;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

const CTRL_D: u8 = 0x04;

#[derive(Debug, PartialEq)]
enum Shown {
    Line(String),
    Sent(String),
    Render(TurnEvent),
    TurnEnd,
    Notice(Push),
    Report(Report),
    Refused(String),
    FollowEnd(String),
    Nothing,
}

fn shown(id: &PairId, followed: Followed, color: bool, msg: ServerMsg) -> Shown {
    match msg {
        ServerMsg::Following { thread } => {
            let label = thread.as_ref().map(|label| strip_controls(label.as_str()));
            Shown::Line(following_line(id, label.as_deref(), followed))
        }
        ServerMsg::Watching { sent, .. } => Shown::Sent(strip_controls(&sent).to_string()),
        ServerMsg::Done { message } => Shown::FollowEnd(message),
        msg => match on_frame(msg) {
            Step::Render(event) => Shown::Render(event),
            Step::Finished => Shown::TurnEnd,
            Step::Screen(screen) => Shown::Line(screen.for_terminal(color).to_string()),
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
    socket: &Path,
    config: AppConfig,
    follow: Option<&PairId>,
) -> Result<(), Box<dyn Error>> {
    warn_if_err(signal::init(), "Failed to initialize signal handler");
    let gate = Arc::new(OutputGate::new());
    let (sink, panes) = display::open(
        &gate,
        config.chat.thinking,
        &config.chat,
        socket.to_path_buf(),
    )?;
    let Dialed::Up(wire) = dial(socket, |stop| greet(socket, stop))? else {
        return Ok(());
    };
    let alert = AlertConfig {
        sound: false,
        notification: false,
        unknown_focus: config.chat.inbox_alert_unknown_focus,
        terminal_status: None,
    };
    let mut remote = RemoteSession::greeted(socket, wire, sink, alert, Vec::new());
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
    let sent = sent_style(&ThemeConfig::from_config_and_env(), color);
    let mut followed = Followed::First;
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
                println!("reconnected");
                continue;
            }
            Err(error) => return Err(error),
        };
        mark = marked(mark, &msg);
        if matches!(&msg, ServerMsg::Notice { text } if *text == left) {
            followed = Followed::First;
        }
        match shown(&id, followed, remote.stdout_is_tty, msg) {
            Shown::Line(line) => {
                followed = Followed::Switched;
                println!("{line}");
            }
            Shown::Sent(text) => {
                remote.shown.resize.begin();
                println!("you: {}", sent.paint(&text));
            }
            Shown::Render(event) => remote.sink.emit(remote_event(event, remote.stdout_is_tty)),
            Shown::TurnEnd => remote.sink.emit(TurnEvent::Idle),
            Shown::Notice(push) => show(&remote.alert, push),
            Shown::Report(report) => inbox::show(&remote, &report),
            Shown::Refused(message) if followed == Followed::First => {
                return Err(message.into());
            }
            Shown::Refused(message) => println!("{message}"),
            Shown::FollowEnd(message) => {
                if !message.is_empty() {
                    println!("{message}");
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
    use ralph_core::chat_thread::{ThreadId, ThreadLabel};
    use ralph_server::chat::serve_proto::{AskKind, PushEvent, WireScreen};

    fn seen(msg: ServerMsg) -> Shown {
        let id = PairId::parse("calm-otter").unwrap();
        shown(&id, Followed::Switched, false, msg)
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
                needs_user: None,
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

    #[test]
    fn a_switch_names_the_pair_and_the_thread_and_a_sent_message_loses_its_controls() {
        let thread = ThreadId::parse("auth").unwrap();
        let following = ServerMsg::Following {
            thread: Some(ThreadLabel::of(&thread)),
        };
        assert_eq!(
            seen(following),
            Shown::Line("pair calm-otter switched to thread auth".into())
        );
        let watching = ServerMsg::Watching {
            sent: "hi\x1b[2J".into(),
            turn: None,
        };
        assert_eq!(seen(watching), Shown::Sent("hi[2J".into()));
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
    fn only_ctrl_d_among_typed_bytes_detaches() {
        assert!(detaches(b"ab\x04"));
        assert!(!detaches(b"typed text\r"));
    }
}
