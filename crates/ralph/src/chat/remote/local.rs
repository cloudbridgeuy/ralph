use super::{Flow, Loss, Refused, RemoteSession};
use crate::chat::diff::{self, DiffContext};
use crate::chat::inbox::Display;
use crate::chat::prompt::screen_columns;
use crate::chat::{agent_style, reply_style, rerender, rex_block, view};
use crate::highlight::{Highlighter, ThemeConfig};
use crate::markdown::MarkdownTheme;
use crate::render::RenderContext;
use ralph_core::chat_help::local_help;
use ralph_core::chat_status::{Route, WebCommand};
use ralph_core::chat_view::{resolve_view_target, view_host, ViewHost};
use ralph_core::diff_command::{DiffArgs, UNCLOSED_DIFF_QUOTE};
use ralph_core::mermaid_file::DIAGRAMS_DIR;
use ralph_core::program_status::Stdout;
use ralph_server::chat::serve_proto::{ClientMsg, ServerMsg};
use std::error::Error;
use std::path::{Path, PathBuf};

pub(super) enum Role {
    Agent,
    Reply,
}

pub(super) fn colored(stdout_is_tty: bool) -> bool {
    stdout_is_tty && std::env::var_os("NO_COLOR").is_none()
}

struct PaintTarget<'a> {
    color: bool,
    store: Option<&'a Path>,
    spec_ui: bool,
    links: ralph_core::program_status::MarkdownLinks,
}

pub(super) fn paint(
    remote: &RemoteSession,
    role: Role,
    store: Option<&Path>,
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
            store,
            spec_ui,
        },
        draw,
    );
}

pub(super) fn paint_reply(color: bool, store: &Path, draw: impl FnOnce(&Display)) {
    let theme = ThemeConfig::from_config_and_env();
    let spec_ui = ralph_server::config::AppConfig::load()
        .map(|config| config.chat.capabilities.spec_ui)
        .unwrap_or(false);
    render(
        &theme,
        reply_style(&theme),
        PaintTarget {
            color,
            links: crate::render::stdout_links(
                std::io::IsTerminal::is_terminal(&std::io::stdout()),
            ),
            store: Some(store),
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
    let diagrams = target.store.map(|store| store.join(DIAGRAMS_DIR));
    let ctx = RenderContext::new(&highlighter, target.color)
        .with_links(target.links)
        .with_spec_ui(target.spec_ui)
        .with_diff(*theme.diff())
        .with_tools(*theme.tools());
    draw(&Display {
        ctx: match &diagrams {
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

pub(super) fn run(remote: &RemoteSession, route: Route) -> Result<Flow, Box<dyn Error>> {
    let Some(store) = served_store(remote)? else {
        return Ok(Flow::Exit);
    };
    let changes = &remote.config.changes;
    let store = store.as_path();
    match route {
        Route::Help(topic) => print!(
            "{}",
            local_help(
                topic.as_ref(),
                screen_columns(),
                store,
                &ralph_server::config::config_path(),
            )
        ),
        Route::View(args) => paint(remote, Role::Agent, Some(store), |display| {
            view::run(&args, display, host(remote, store).as_ref());
        }),
        Route::Rerender(n) => paint(remote, Role::Reply, Some(store), |display| {
            rerender::run(&n, store, display, &remote.shown.resize);
        }),
        Route::Diff(DiffArgs::Target(target)) => diff::run(&DiffContext { changes, store }, target),
        Route::Diff(DiffArgs::Usage(usage)) => println!("{usage}"),
        Route::Diff(DiffArgs::UnclosedQuote) => println!("{UNCLOSED_DIFF_QUOTE}"),
        _ => {}
    }
    Ok(Flow::Continue)
}
