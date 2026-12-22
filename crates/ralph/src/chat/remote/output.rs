use super::idle::lock;
use super::liveness::{reconnect, send_ping};
use super::{
    dial, display, greet, inbox, on_frame, remote_event, show, Dialed, Loss, Push, RemoteSession,
    Report, Step,
};
use crate::ansi::{fg, BOLD, RESET};
use crate::chat::prompt::screen_columns;
use crate::chat::terminal::{poll_input, read_input, Input, PartialMode};
use crate::highlight::ThemeConfig;
use crate::render::TerminalSurface;
use crate::signal;
use crate::stream_processor::{BlockRenderer, OutputBlock};
use crate::turn_sink::{spin, ReplyWidth};
use crate::ui_theme::UiColors;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_pair::{
    arrival_notice, left_line, only_prompt, Arrival, ArrivalNotice, Came, Followed, PairId,
    PairRole, PairSeat, Place, ThreadFacts,
};
use ralph_core::chat_thread::ThreadRef;
use ralph_core::chunk::parse_chunks;
use ralph_core::code_frame::Columns;
use ralph_core::inbox_alert::AlertConfig;
use ralph_core::pane_style::{rule_header, Line, Part, Pill, RuleHeader, Tone};
use ralph_core::sanitize::strip_controls;
use ralph_core::serve_access::ConnectTarget;
use ralph_core::turn_event::TurnEvent;
use ralph_server::chat::port::SessionPort;
use ralph_server::chat::serve_proto::{ClientMsg, FollowMark, ServerMsg};
use ralph_server::config::{AppConfig, ChatSection};
use ralph_server::subprocess::OutputGate;
use ralph_server::warn::warn_if_err;
use std::error::Error;
use std::sync::mpsc::sync_channel;
use std::sync::Arc;
use std::time::Instant;

const CTRL_D: u8 = 0x04;

#[derive(Debug, PartialEq)]
enum Shown {
    Line(String),
    Aside { title: String, line: String },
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
            Step::Screen(screen) => {
                let line = screen.for_terminal(ui.is_some()).to_string();
                match screen.title {
                    Some(title) => Shown::Aside { title, line },
                    None => Shown::Line(line),
                }
            }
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

fn sent_line(renderer: &mut BlockRenderer, text: &str) -> String {
    renderer.start_reply();
    let blocks: Vec<_> = parse_chunks(text)
        .into_iter()
        .map(OutputBlock::text)
        .collect();
    let body = renderer.render(&blocks);
    format!("you: {}\n", body.trim_end_matches('\n'))
}

pub(crate) fn inked(line: &Line, ui: Option<&UiColors>) -> String {
    let Some(ui) = ui else {
        return line.plain();
    };
    let ink = |part: &Part| {
        let text = &part.text;
        match part.tone {
            Tone::Plain => text.clone(),
            Tone::Dim => format!("{}{text}{RESET}", fg(Some(ui.rule))),
            Tone::Warning => format!("{}{text}{RESET}", fg(Some(ui.warning))),
            Tone::Failed => format!("{}{text}{RESET}", fg(Some(ui.ask_error))),
            Tone::Title => format!("{BOLD}{}{text}{RESET}", fg(Some(ui.ask_header))),
            Tone::Done => format!("{}{text}{RESET}", fg(Some(ui.ask_ok))),
            Tone::Attention => format!("{}{text}{RESET}", fg(Some(ui.warning))),
            Tone::Blocked => format!("{}{text}{RESET}", fg(Some(ui.ask_error))),
            Tone::Active => format!("{}{text}{RESET}", fg(Some(ui.spinner))),
            Tone::Pill(Pill::Ask) => format!("{BOLD}{}{text}{RESET}", fg(Some(ui.warning))),
            Tone::Pill(Pill::Mode(_)) => format!("{BOLD}{text}{RESET}"),
        }
    };
    line.0.iter().map(ink).collect()
}

fn painted(notice: &ArrivalNotice, ui: Option<&UiColors>) -> String {
    if ui.is_none() {
        return notice.plain();
    }
    let header = inked(&notice.header, ui);
    match &notice.facts {
        Some(facts) => format!("{header}\n{facts}"),
        None => header,
    }
}

fn aside(title: &str, line: &str, playing: bool, width: Columns, ui: Option<&UiColors>) -> String {
    if !playing {
        return line.to_string();
    }
    let header = RuleHeader {
        title,
        origin: None,
        tail: None,
    };
    format!("{}\n{line}", inked(&rule_header(&header, width), ui))
}

fn arrival_line(arrival: &Arrival<'_>, width: Columns, ui: Option<&UiColors>) -> Option<String> {
    if matches!(arrival.came, Came::From(from) if from == arrival.at) {
        return None;
    }
    Some(format!(
        "\n{}",
        painted(&arrival_notice(arrival, width), ui)
    ))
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
    let unmarked = ChatSection {
        terminal_status: false,
        ..config.chat.clone()
    };
    let (sink, panes) = display::open(&gate, config.chat.thinking, &unmarked, target.clone())?;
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
    let surface = TerminalSurface::stdout();
    let color = surface.has_color();
    let theme = ThemeConfig::from_config_and_env();
    let mut sent = BlockRenderer::new(Some(theme.clone()), color)?.with_links(surface.links());
    sent.set_spec_ui(remote.config.chat.capabilities.spec_ui);
    sent.set_diagrams(super::local::client_diagrams_dir(), *theme.ui());
    let ui = color.then(|| *theme.ui());
    let mut followed = Followed::First;
    let mut came = Came::First;
    let mut mark = None;
    let mut playing = false;
    let mut spinning = None;
    let mut parked: Vec<(Place, TurnEvent)> = Vec::new();
    let left = left_line(&id);
    let (above, redrawn) = sync_channel(16);
    let mut redraw = None;
    let mut last_ping = Instant::now();
    loop {
        let read = remote.read_frame_with_tick(None, stop, || {
            let mut wire = lock(&remote.stream);
            if wire.liveness.ping_due(last_ping.elapsed()) {
                last_ping = Instant::now();
                let _ = send_ping(&mut wire);
            }
            drop(wire);
            while let Ok(text) = redrawn.try_recv() {
                remote.printer.text(&text);
            }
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
            Shown::Aside { title, line } => {
                followed = Followed::Switched;
                let width = Columns(u16::try_from(screen_columns()).unwrap_or(u16::MAX));
                remote
                    .printer
                    .line(&aside(&title, &line, playing, width, ui.as_ref()));
            }
            Shown::Arrived(place, facts) => {
                followed = Followed::Switched;
                remote.sink.emit(TurnEvent::Idle);
                if let (Came::From(left), Some(event)) = (&came, spinning.take()) {
                    parked.push((left.clone(), event));
                }
                let arrival = Arrival {
                    pair: &id,
                    at: &place,
                    came: &came,
                    facts: facts.as_ref(),
                };
                let width = Columns(u16::try_from(screen_columns()).unwrap_or(u16::MAX));
                if let Some(line) = arrival_line(&arrival, width, ui.as_ref()) {
                    remote.printer.line(&line);
                }
                if redraw.is_none() || !matches!(&came, Came::From(from) if *from == place) {
                    remote.shown.resize.begin();
                    drop(redraw.take());
                    let thread = match &place {
                        Place::Main => None,
                        Place::Thread(label) => ThreadRef::parse(label.as_str()).ok(),
                    };
                    redraw = Some(remote.shown.redraw(
                        target.clone(),
                        thread,
                        color,
                        above.clone(),
                    ));
                }
                came = Came::From(place);
                playing = false;
                remote.shown.idle();
            }
            Shown::Sent(text) => {
                playing = true;
                remote.shown.resize.begin();
                remote.shown.busy();
                remote.printer.text(&sent_line(&mut sent, &text));
                spinning = parked
                    .iter()
                    .position(|(place, _)| matches!(&came, Came::From(here) if here == place))
                    .map(|at| parked.swap_remove(at).1);
                if let Some(event) = &spinning {
                    remote.sink.emit(event.clone());
                }
            }
            Shown::Render(event) => {
                if spin(&event).is_some() {
                    spinning = Some(event.clone());
                }
                remote.sink.emit(remote_event(event, remote.stdout_is_tty));
            }
            Shown::TurnEnd => {
                playing = false;
                spinning = None;
                remote.sink.emit(TurnEvent::Idle);
                remote.shown.idle();
            }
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
    use super::super::frame::Need;
    use super::*;
    use crate::ansi::{fg, BOLD, RESET};
    use crate::frame::strip_ansi;
    use crate::render::{render_markdown, AnsiColor, RenderContext};
    use ralph_core::chat_pair::{LastTurn, WorkerCount};
    use ralph_core::chat_thread::{ThreadId, ThreadLabel};
    use ralph_core::program_status::MarkdownLinks;
    use ralph_core::stream::blocks::{StreamCollector, VerboseToolsConfig};
    use ralph_server::chat::serve_proto::{AskKind, PushEvent, WireScreen};
    use ralph_server::disk_files::DiskFiles;

    fn seen(msg: ServerMsg) -> Shown {
        shown(None, msg)
    }

    fn sent_fixture(text: &str, surface: TerminalSurface) -> String {
        let msg = ServerMsg::Watching {
            sent: text.into(),
            turn: None,
        };
        let Shown::Sent(text) = shown(None, msg) else {
            panic!("sent")
        };
        let mut renderer = BlockRenderer::new(Some(ThemeConfig::default()), surface.has_color())
            .unwrap()
            .with_links(surface.links());
        sent_line(&mut renderer, &text)
    }

    fn reply(text: &str, surface: TerminalSurface) -> String {
        let (highlighter, markdown) = crate::chat::reply_style(&ThemeConfig::default());
        let ctx = RenderContext::new(&highlighter, surface.has_color()).with_links(surface.links());
        format!(
            "you: {}\n",
            render_markdown(&ctx, text, &markdown).trim_end_matches('\n')
        )
    }

    fn color_surface() -> TerminalSurface {
        TerminalSurface::Tty {
            color: AnsiColor::Enabled,
            links: MarkdownLinks::Visible,
        }
    }

    #[test]
    fn sent_markdown_formats_prose_and_code() {
        let text = "# Heading\n\n**bold** and *emphasis* and `code`\n\n- item\n\n```rust\nfn main() {}\n```";
        assert_eq!(
            sent_fixture(text, color_surface()),
            reply(text, color_surface())
        );
    }

    #[test]
    fn sent_markdown_keeps_one_label_across_blocks() {
        let text = "# Heading\n\n**second block**";
        let actual = sent_fixture(text, color_surface());
        assert_eq!(actual.matches("you: ").count(), 1);
        assert!(actual.starts_with("you: "));
        assert!(actual.ends_with('\n'));
        assert_eq!(actual, reply(text, color_surface()));
    }

    #[test]
    fn sent_markdown_plain_address_matches_reply() {
        let text = "@w1 keep this text";
        let actual = sent_fixture(text, color_surface());
        assert_eq!(strip_ansi(&actual), format!("you: {text}\n"));
        assert_eq!(actual, reply(text, color_surface()));
        let punctuation = "Keep * and _ and # here";
        assert_eq!(
            sent_fixture(punctuation, color_surface()),
            reply(punctuation, color_surface())
        );
    }

    #[test]
    fn sent_markdown_strips_controls_before_parsing() {
        let text = "# Head\x1bing\n\n**bo\x1bld**";
        assert_eq!(
            sent_fixture(text, color_surface()),
            reply("# Heading\n\n**bold**", color_surface())
        );
    }

    #[test]
    fn sent_markdown_links_show_destination_without_color() {
        let text = "[site](https://example.com)";
        for surface in [
            TerminalSurface::Tty {
                color: AnsiColor::Disabled,
                links: MarkdownLinks::Visible,
            },
            TerminalSurface::NotTty,
        ] {
            let actual = sent_fixture(text, surface);
            assert_eq!(actual, reply(text, surface));
            assert!(actual.contains("https://example.com"));
            assert!(!actual.contains("]("));
        }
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
                needs_user: Some(Need::Stopped("auth: send-it stopped".into())),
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
    fn a_same_thread_arrival_prints_nothing() {
        let pair = PairId::parse("calm-otter").unwrap();
        let auth_place = Place::Thread(auth());
        let facts = ThreadFacts {
            last: LastTurn::Running,
            workers: WorkerCount {
                running: 1,
                blocked: 0,
            },
            unread: 2,
        };
        let same_thread = Arrival {
            pair: &pair,
            at: &auth_place,
            came: &Came::From(auth_place.clone()),
            facts: Some(&facts),
        };
        assert_eq!(arrival_line(&same_thread, Columns(64), None), None);
        let same_main = Arrival {
            pair: &pair,
            at: &Place::Main,
            came: &Came::From(Place::Main),
            facts: None,
        };
        assert_eq!(arrival_line(&same_main, Columns(64), None), None);
        let first = Arrival {
            pair: &pair,
            at: &auth_place,
            came: &Came::First,
            facts: None,
        };
        let first_line = arrival_line(&first, Columns(64), None).unwrap();
        assert!(
            first_line.contains("following calm-otter"),
            "{first_line:?}"
        );
        let switched = Arrival {
            pair: &pair,
            at: &auth_place,
            came: &Came::From(Place::Main),
            facts: None,
        };
        let switched_line = arrival_line(&switched, Columns(64), None).unwrap();
        assert!(switched_line.contains("auth ← main"), "{switched_line:?}");
    }

    #[test]
    fn a_screen_is_plain_when_colour_is_off_on_a_terminal() {
        let screen = WireScreen {
            text: "No live workers.".into(),
            styled: "\x1b[1mNo live workers.\x1b[0m".into(),
            title: None,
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
            title: None,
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

    fn staged(title: Option<&str>) -> WireScreen {
        WireScreen {
            text: "staged-zq".into(),
            styled: "staged-zq".into(),
            title: title.map(str::to_string),
        }
    }

    #[test]
    fn a_screen_between_turn_frames_prints_under_a_rule_header() {
        let Shown::Aside { title, line } = seen(ServerMsg::Screen(staged(Some("/stage")))) else {
            panic!("aside")
        };
        let header = RuleHeader {
            title: "/stage",
            origin: None,
            tail: None,
        };
        let ruled = rule_header(&header, Columns(30)).plain();
        assert_eq!(
            aside(&title, &line, true, Columns(30), None),
            format!("{ruled}\nstaged-zq")
        );
    }

    #[test]
    fn a_screen_while_idle_prints_as_before() {
        let Shown::Aside { title, line } = seen(ServerMsg::Screen(staged(Some("/stage")))) else {
            panic!("aside")
        };
        assert_eq!(aside(&title, &line, false, Columns(30), None), "staged-zq");
        assert_eq!(
            seen(ServerMsg::Screen(staged(None))),
            Shown::Line("staged-zq".into())
        );
    }
}
