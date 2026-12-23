use super::idle::lock;
use super::{Flow, Loss, Refused, RemoteSession};
use crate::ansi::{DIM, RESET};
use crate::chat::diff;
use crate::chat::inbox::Display;
use crate::chat::mute::Alerts;
use crate::chat::prompt::screen_columns;
use crate::chat::{agent_style, reply_style, rerender, rex_block, view};
use crate::highlight::{Highlighter, ThemeConfig};
use crate::markdown::MarkdownTheme;
use crate::render::RenderContext;
use crate::signal;
use chrono::{Local, Utc};
use ralph_core::changes::NO_CHANGES;
use ralph_core::chat_help::{local_help, Topic};
use ralph_core::chat_mute::{begin, MuteCommand, MuteOutcome, MUTE_USAGE};
use ralph_core::chat_runs::Lands;
use ralph_core::chat_status::{Route, WebCommand};
use ralph_core::chat_view::{
    resolve_view_target, view_host, view_split_notice, ViewHost, ViewMode, ViewRequest, ViewUsage,
};
use ralph_core::diff_command::{DiffArgs, DiffTarget, UNCLOSED_DIFF_QUOTE};
use ralph_core::mermaid_file::DIAGRAMS_DIR;
use ralph_core::program_status::Stdout;
use ralph_server::chat::serve_proto::{ClientMsg, MuteOp, ServerMsg, SessionMeta, Shows};
use std::error::Error;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

pub(super) enum Role {
    Agent,
    Reply,
}

pub(super) fn colored(stdout_is_tty: bool) -> bool {
    use crate::render::{AnsiColor, TerminalSurface};
    TerminalSurface::resolve(
        Stdout::from_is_terminal(stdout_is_tty),
        AnsiColor::from_env(),
        None,
    )
    .has_color()
}

pub(super) fn client_cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ralph")
}

pub(super) fn client_diagrams_dir() -> PathBuf {
    client_cache_dir().join(DIAGRAMS_DIR)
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
        .with_tools(*theme.tools())
        .with_ui(ui);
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
    let mut out = Vec::new();
    let flow = web_to(remote, command, remote.stdout_is_tty, &mut out);
    if !out.is_empty() {
        remote.printer.text(&String::from_utf8_lossy(&out));
    }
    flow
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
            remote
                .printer
                .line(&"Web stopped because the store changed.");
            return Ok(Flow::Continue);
        }
        if !store.is_dir() {
            writeln!(
                out,
                "Cannot start /web from a remote host: store {} is not present locally. Run /web on the host running ralph serve.",
                store.display()
            )?;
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
        remote.printer.line(&"Could not start web for this store.");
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
            remote.printer.line(&reply);
            return Ok(Flow::Continue);
        }
    };
    let Some(reply) = remote.ask(&ClientMsg::Mute { op })? else {
        return Ok(Flow::Exit);
    };
    remote
        .printer
        .line(&apply_mute_reply(&remote.alert, op, reply));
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
            remote.printer.line(&message);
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
                let shown = format!(
                    "{DIM}{}{RESET}\n{}",
                    reprint.header,
                    view::render(display, &reprint.markdown)
                );
                if !remote.relayed(&shown, Shows::Result) {
                    rerender::print_reprint(&reprint, display, &remote.shown.resize);
                }
            });
        }
        ServerMsg::Error { message } => remote.printer.line(&message),
        _ => remote
            .printer
            .line(&"ralph serve did not answer the rerender request"),
    }
    Ok(Flow::Continue)
}

fn ask_utf8_blob(
    remote: &RemoteSession,
    request: &ClientMsg,
) -> Result<Option<(String, ServerMsg)>, Box<dyn Error>> {
    remote.write(request)?;
    let mut text = String::new();
    loop {
        let Some(msg) = remote.read_reply(signal::is_terminated)? else {
            return Ok(None);
        };
        match msg {
            ServerMsg::BlobChunk(chunk) => match chunk {
                ralph_core::serve_remote::BlobChunk::Utf8(part) => text.push_str(&part),
                ralph_core::serve_remote::BlobChunk::Base64(_) => {
                    return Err("expected UTF-8 blob chunk".into());
                }
            },
            terminal => return Ok(Some((text, terminal))),
        }
    }
}

fn run_diff(remote: &RemoteSession, target: DiffTarget) -> Result<Flow, Box<dyn Error>> {
    let thread = remote.attached.borrow().clone();
    let Some((text, reply)) = ask_utf8_blob(remote, &ClientMsg::Diff { thread, target })? else {
        return Ok(Flow::Exit);
    };
    match reply {
        ServerMsg::DiffDone { note, empty } => {
            if let Some(note) = note {
                remote.say(Lands::Output, &note);
            }
            if empty {
                remote.say(Lands::Output, NO_CHANGES);
            } else if !remote.relayed(&text, Shows::Result) {
                diff::page_bytes(
                    &remote.config.changes,
                    text.as_bytes(),
                    remote.stdout_is_tty,
                );
            }
        }
        ServerMsg::Error { message } => remote.printer.line(&message),
        _ => remote
            .printer
            .line(&"ralph serve did not answer the diff request"),
    }
    Ok(Flow::Continue)
}

fn write_view_cache(shown: &str, text: &str) -> std::io::Result<PathBuf> {
    let dir = client_cache_dir().join("views");
    std::fs::create_dir_all(&dir)?;
    let stem = Path::new(shown)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty() && !name.contains(['/', '\\']))
        .unwrap_or("view.md");
    let path = dir.join(format!("{}-{stem}", std::process::id()));
    std::fs::write(&path, text)?;
    Ok(path)
}

fn run_view(
    remote: &RemoteSession,
    args: Result<ViewRequest, ViewUsage>,
) -> Result<Flow, Box<dyn Error>> {
    let request = match args {
        Ok(request) => request,
        Err(usage) => {
            remote.printer.line(&usage);
            return Ok(Flow::Continue);
        }
    };
    let thread = remote.attached.borrow().clone();
    let Some((text, reply)) = ask_utf8_blob(
        remote,
        &ClientMsg::View {
            thread,
            path: request.path,
        },
    )?
    else {
        return Ok(Flow::Exit);
    };
    match reply {
        ServerMsg::ViewDone { shown, .. } => {
            let cache_store = client_cache_dir();
            let view_host = match request.mode {
                ViewMode::Default => host(remote, &cache_store),
                ViewMode::Inline => None,
            };
            if let Some(view_host) = view_host {
                match write_view_cache(shown.as_str(), &text)
                    .map_err(|error| error.to_string())
                    .and_then(|cached| view::open(&view_host, &cached))
                {
                    Ok(place) => {
                        remote.say(
                            Lands::Output,
                            &format!("opened {} in {place}", shown.as_str()),
                        );
                        return Ok(Flow::Continue);
                    }
                    Err(error) => remote.printer.line(&view_split_notice(&error)),
                }
            }
            let diagrams = client_diagrams_dir();
            paint(remote, Role::Reply, Some(diagrams.as_path()), |display| {
                remote.show(&view::render(display, &text));
            });
        }
        ServerMsg::Error { message } => remote.printer.line(&message),
        _ => remote
            .printer
            .line(&"ralph serve did not answer the view request"),
    }
    Ok(Flow::Continue)
}

pub(super) fn run(remote: &RemoteSession, route: Route) -> Result<Flow, Box<dyn Error>> {
    match route {
        Route::Help(topic) => {
            let meta = lock(&remote.stream).meta.clone();
            remote.show(&help_text(topic.as_ref(), meta.as_ref()));
            Ok(Flow::Continue)
        }
        Route::Rerender(n) => run_rerender(remote, n),
        Route::View(args) => run_view(remote, args),
        Route::Diff(DiffArgs::Target(target)) => run_diff(remote, target),
        Route::Diff(DiffArgs::Usage(usage)) => {
            remote.printer.line(&usage);
            Ok(Flow::Continue)
        }
        Route::Diff(DiffArgs::UnclosedQuote) => {
            remote.printer.line(&UNCLOSED_DIFF_QUOTE);
            Ok(Flow::Continue)
        }
        _ => Ok(Flow::Continue),
    }
}

#[cfg(test)]
mod tests {
    use super::super::handle;
    use super::super::printer::Printer;
    use super::super::tests::pair_session;
    use super::*;
    use ralph_core::serve_remote::{BlobChunk, RemotePath};
    use ralph_server::chat::serve_proto::encode_frame;
    use ralph_server::config::theme::RoleTheme;
    use ralph_server::config::AgentTheme;
    use std::collections::BTreeMap;
    use std::fmt;
    use std::io::Write;
    use std::net::Shutdown;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    struct Recorder(Arc<Mutex<String>>);

    impl Printer for Recorder {
        fn line(&self, text: &dyn fmt::Display) {
            if let Ok(mut out) = self.0.lock() {
                out.push_str(&text.to_string());
                out.push('\n');
            }
        }

        fn text(&self, text: &dyn fmt::Display) {
            if let Ok(mut out) = self.0.lock() {
                out.push_str(&text.to_string());
            }
        }
    }

    #[test]
    fn remote_view_uses_assistant_theme_for_link_and_bold() {
        let (mut session, mut server) = pair_session(Duration::from_secs(2));
        session.stdout_is_tty = true;
        session.config.theme.agent = Some(AgentTheme::Role(RoleTheme {
            code: None,
            colors: BTreeMap::from([
                ("link".to_string(), "#123456".to_string()),
                ("bold".to_string(), "#654321".to_string()),
            ]),
        }));
        let captured = Arc::new(Mutex::new(String::new()));
        session.printer = Arc::new(Recorder(Arc::clone(&captured)));

        let markdown = "[label](https://example.com)\n\n**bold**\n";
        server
            .write_all(
                encode_frame(1, &ServerMsg::BlobChunk(BlobChunk::Utf8(markdown.into()))).as_bytes(),
            )
            .unwrap();
        server
            .write_all(
                encode_frame(
                    1,
                    &ServerMsg::ViewDone {
                        shown: RemotePath::parse("/remote/README.md").unwrap(),
                        base_dir: RemotePath::parse("/remote").unwrap(),
                    },
                )
                .as_bytes(),
            )
            .unwrap();
        server.shutdown(Shutdown::Write).unwrap();

        let flow = handle(&session, "/view --inline README.md");
        assert!(flow.is_ok(), "view failed: {flow:?}");

        let output = captured.lock().unwrap().clone();
        let diagrams = client_diagrams_dir();
        let mut expected_reply = String::new();
        paint(&session, Role::Reply, Some(diagrams.as_path()), |display| {
            expected_reply = view::render(display, markdown);
        });
        let mut expected_agent = String::new();
        paint(&session, Role::Agent, Some(diagrams.as_path()), |display| {
            expected_agent = view::render(display, markdown);
        });

        assert_ne!(
            expected_reply, expected_agent,
            "test setup must distinguish assistant and agent palettes"
        );
        assert!(
            !output.contains("38;2;18;52;86m") && !output.contains("38;2;101;67;33m"),
            "remote /view used agent palette colours: {output:?}"
        );
        assert_eq!(output, expected_reply);
    }
}
