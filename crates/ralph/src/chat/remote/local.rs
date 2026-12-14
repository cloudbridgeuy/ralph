use super::idle::lock;
use super::{Flow, Loss, Refused, RemoteSession};
use crate::chat::diff::{self, DiffContext};
use crate::chat::inbox::Display;
use crate::chat::mute::Alerts;
use crate::chat::prompt::screen_columns;
use crate::chat::{agent_style, reply_style, rerender, rex_block, view};
use crate::highlight::{Highlighter, ThemeConfig};
use crate::markdown::MarkdownTheme;
use crate::render::RenderContext;
use chrono::{Local, Utc};
use ralph_core::chat_help::{local_help, Topic};
use ralph_core::chat_mute::{begin, MuteCommand, MuteOutcome, MUTE_USAGE};
use ralph_core::chat_status::{Route, WebCommand};
use ralph_core::chat_view::{resolve_view_target, view_host, ViewHost};
use ralph_core::diff_command::{DiffArgs, UNCLOSED_DIFF_QUOTE};
use ralph_core::mermaid_file::DIAGRAMS_DIR;
use ralph_core::program_status::Stdout;
use ralph_server::chat::serve_proto::{ClientMsg, MuteOp, ServerMsg, SessionMeta};
use std::error::Error;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

pub(super) enum Role {
    Agent,
    Reply,
}

pub(super) fn colored(stdout_is_tty: bool) -> bool {
    stdout_is_tty && std::env::var_os("NO_COLOR").is_none()
}

pub(super) fn client_diagrams_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ralph")
        .join(DIAGRAMS_DIR)
}

struct PaintTarget<'a> {
    color: bool,
    diagrams: Option<&'a Path>,
    spec_ui: bool,
    links: ralph_core::program_status::MarkdownLinks,
}

pub(super) fn paint(
    remote: &RemoteSession,
    role: Role,
    diagrams: Option<&Path>,
    draw: impl FnOnce(&Display),
) {
    let theme = ThemeConfig::from_config_and_env();
    let (style, spec_ui) = match role {
        Role::Agent => (agent_style(&theme, &remote.config.theme), true),
        Role::Reply => (reply_style(&theme), remote.config.chat.capabilities.spec_ui),
    };
    render(
        &theme,
        style,
        PaintTarget {
            color: colored(remote.stdout_is_tty),
            links: crate::render::stdout_links(remote.stdout_is_tty),
            diagrams,
            spec_ui,
        },
        draw,
    );
}

pub(super) fn paint_reply(color: bool, spec_ui: bool, draw: impl FnOnce(&Display)) {
    let theme = ThemeConfig::from_config_and_env();
    let diagrams = client_diagrams_dir();
    render(
        &theme,
        reply_style(&theme),
        PaintTarget {
            color,
            links: crate::render::stdout_links(
                std::io::IsTerminal::is_terminal(&std::io::stdout()),
            ),
            diagrams: Some(diagrams.as_path()),
            spec_ui,
        },
        draw,
    );
}

fn render(
    theme: &ThemeConfig,
    (highlighter, markdown): (Highlighter, MarkdownTheme),
    target: PaintTarget<'_>,
    draw: impl FnOnce(&Display),
) {
    let ui = *theme.ui();
    let ctx = RenderContext::new(&highlighter, target.color)
        .with_links(target.links)
        .with_spec_ui(target.spec_ui)
        .with_diff(*theme.diff())
        .with_tools(*theme.tools());
    draw(&Display {
        ctx: match target.diagrams {
            Some(dir) => ctx.with_diagrams(dir, ui),
            None => ctx,
        },
        theme: &markdown,
        color: target.color,
        ui,
    });
}

fn host(remote: &RemoteSession, store: &Path) -> Option<ViewHost> {
    let (target, _) = resolve_view_target(remote.config.chat.view.as_deref());
    view_host(
        target,
        Stdout::from_is_terminal(remote.stdout_is_tty),
        view::rex_host(rex_block(|name| std::env::var(name).ok()), store),
    )
}

pub(super) fn served_store(remote: &RemoteSession) -> Result<Option<PathBuf>, Box<dyn Error>> {
    let thread = remote.attached.borrow().clone();
    match remote.ask(&ClientMsg::Store {
        thread: thread.clone(),
    }) {
        Err(error) => {
            if !error.is::<Loss>() {
                remote.web.borrow_mut().stop();
            }
            Err(error)
        }
        Ok(reply) => match reply {
            None => Ok(None),
            Some(ServerMsg::Store { path }) => {
                if remote.web.borrow().active() {
                    let id = thread
                        .as_ref()
                        .and_then(|_| ralph_core::chat_thread::fork_of(&path).map(|(_, id)| id));
                    if thread.is_some() && id.is_none() {
                        remote.web.borrow_mut().stop();
                    } else {
                        remote.web.borrow_mut().retain_root(&path, id.as_ref());
                    }
                }
                Ok(Some(path))
            }
            Some(ServerMsg::Error { message }) => {
                remote.web.borrow_mut().stop();
                Err(Refused(message).into())
            }
            Some(_) => {
                remote.web.borrow_mut().stop();
                Err("ralph serve did not answer the store request".into())
            }
        },
    }
}

impl RemoteSession {
    pub(super) fn refresh_web(&self) {
        if self.web.borrow().active() {
            match served_store(self) {
                Ok(Some(_)) => {}
                Err(error) if error.is::<Loss>() => {}
                _ => self.web.borrow_mut().stop(),
            }
        }
    }
}

pub(super) fn web(remote: &RemoteSession, command: WebCommand) -> Result<Flow, Box<dyn Error>> {
    web_to(
        remote,
        command,
        remote.stdout_is_tty,
        &mut std::io::stdout(),
    )
}

pub(super) fn web_to(
    remote: &RemoteSession,
    command: WebCommand,
    tty: bool,
    out: &mut dyn std::io::Write,
) -> Result<Flow, Box<dyn Error>> {
    let needs_store = matches!(command, WebCommand::Show(_));
    let was_active = remote.web.borrow().active();
    let store = if needs_store {
        let Some(store) = served_store(remote)? else {
            return Ok(Flow::Exit);
        };
        if was_active && !remote.web.borrow().active() {
            println!("Web stopped because the store changed.");
            return Ok(Flow::Continue);
        }
        store
    } else {
        PathBuf::new()
    };
    let attached = remote.attached.borrow().is_some();
    let id = attached
        .then(|| ralph_core::chat_thread::fork_of(&store).map(|(_, id)| id))
        .flatten();
    if needs_store && attached && id.is_none() {
        remote.web.borrow_mut().stop();
        println!("Could not start web for this store.");
        return Ok(Flow::Continue);
    }
    remote
        .web
        .borrow_mut()
        .command(command, (&store, id.as_ref()), tty, out)?;
    Ok(Flow::Continue)
}

pub(super) fn help_text(topic: Option<&Topic>, meta: Option<&SessionMeta>) -> String {
    let store = meta.map_or("serve", |meta| meta.store.as_str());
    let local_config = ralph_server::config::config_path();
    let config = meta.map_or(local_config.as_path(), |meta| {
        Path::new(meta.config_path.as_str())
    });
    local_help(topic, screen_columns(), Path::new(store), config)
}

pub(super) fn mute_request(command: MuteCommand) -> Result<MuteOp, String> {
    match command {
        MuteCommand::Refused(reply) => Err(reply),
        MuteCommand::Stop => Ok(MuteOp::Clear),
        MuteCommand::Status => Ok(MuteOp::Status),
        MuteCommand::Start { scope, span } => begin(scope, span, Utc::now(), &Local)
            .map(|mute| MuteOp::Set { mute })
            .map_err(|error| format!("{error}\n{MUTE_USAGE}")),
    }
}

pub(super) fn apply_mute_reply(alerts: &Alerts, op: MuteOp, reply: ServerMsg) -> String {
    match reply {
        ServerMsg::Mute { mute, was_muted } => {
            alerts.sync_remote(mute);
            let outcome = match op {
                MuteOp::Set { mute: started } => MuteOutcome::Started(mute.unwrap_or(started)),
                MuteOp::Clear if was_muted => MuteOutcome::Unmuted,
                MuteOp::Clear => MuteOutcome::AlreadyUnmuted,
                MuteOp::Status => MuteOutcome::Status(mute),
            };
            alerts.format_remote_reply(&outcome)
        }
        ServerMsg::Error { message } => message,
        _ => "ralph serve did not answer the mute request".to_string(),
    }
}

pub(super) fn run_mute(
    remote: &RemoteSession,
    command: MuteCommand,
) -> Result<Flow, Box<dyn Error>> {
    let op = match mute_request(command) {
        Ok(op) => op,
        Err(reply) => {
            println!("{reply}");
            return Ok(Flow::Continue);
        }
    };
    let Some(reply) = remote.ask(&ClientMsg::Mute { op })? else {
        return Ok(Flow::Exit);
    };
    println!("{}", apply_mute_reply(&remote.alert, op, reply));
    Ok(Flow::Continue)
}

pub(super) fn run_rerender(
    remote: &RemoteSession,
    n: Result<usize, String>,
) -> Result<Flow, Box<dyn Error>> {
    let nth = match n.and_then(|n| {
        NonZeroUsize::new(n).ok_or_else(|| "reply number must be at least 1".to_string())
    }) {
        Ok(nth) => nth,
        Err(message) => {
            println!("{message}");
            return Ok(Flow::Continue);
        }
    };
    let thread = remote.attached.borrow().clone();
    let Some(reply) = remote.ask(&ClientMsg::Reprint { thread, nth })? else {
        return Ok(Flow::Exit);
    };
    match reply {
        ServerMsg::Reprint { reprint } => {
            let diagrams = client_diagrams_dir();
            paint(remote, Role::Reply, Some(diagrams.as_path()), |display| {
                rerender::print_reprint(&reprint, display, &remote.shown.resize);
            });
        }
        ServerMsg::Error { message } => println!("{message}"),
        _ => println!("ralph serve did not answer the rerender request"),
    }
    Ok(Flow::Continue)
}

pub(super) fn run(remote: &RemoteSession, route: Route) -> Result<Flow, Box<dyn Error>> {
    match route {
        Route::Help(topic) => {
            let meta = lock(&remote.stream).meta.clone();
            print!("{}", help_text(topic.as_ref(), meta.as_ref()));
            return Ok(Flow::Continue);
        }
        Route::Rerender(n) => return run_rerender(remote, n),
        _ => {}
    }
    let Some(store) = served_store(remote)? else {
        return Ok(Flow::Exit);
    };
    let changes = &remote.config.changes;
    let store = store.as_path();
    let diagrams = client_diagrams_dir();
    match route {
        Route::View(args) => paint(remote, Role::Agent, Some(diagrams.as_path()), |display| {
            view::run(&args, display, host(remote, store).as_ref());
        }),
        Route::Diff(DiffArgs::Target(target)) => diff::run(&DiffContext { changes, store }, target),
        Route::Diff(DiffArgs::Usage(usage)) => println!("{usage}"),
        Route::Diff(DiffArgs::UnclosedQuote) => println!("{UNCLOSED_DIFF_QUOTE}"),
        _ => {}
    }
    Ok(Flow::Continue)
}
