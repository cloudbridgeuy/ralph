use super::connection::{live_snapshot, slot};
use super::Host;
use crate::chat::route::{run_typed, TypedCommand};
use crate::chat::thread_cmd::append_row;
use crate::frame::strip_ansi;
use ralph_core::chat_local::CommandRecord;
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_runs::{not_served, runs, Runs};
use ralph_core::chat_socket::MAX_FRAME_BYTES;
use ralph_core::chat_status::{route_input, EmptySubmit, Route};
use ralph_core::chat_thread_cmd::ThreadOp;
use ralph_core::serve_supervisor::Effect;
use ralph_server::chat::memory::Store;
use ralph_server::chat::port::SessionPort;
use ralph_server::chat::serve_proto::{encode_frame, ServerMsg, WireScreen};
use ralph_server::chat::workers_remote::RemoteStatus;
use std::collections::BTreeSet;

pub(super) struct Caller<'a> {
    pub(super) width: u16,
    pub(super) links: ralph_core::program_status::MarkdownLinks,
    pub(super) remote: &'a RemoteStatus,
}

pub(super) fn command(
    host: &Host,
    key: &SessionKey,
    line: &str,
    caller: &Caller,
) -> (ServerMsg, Vec<Effect>) {
    let route = route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new());
    if runs(&route) != Runs::Command {
        let message = not_served(line);
        return (ServerMsg::Error { message }, Vec::new());
    }
    let mid_turn = route.runs_mid_turn();
    let run = |key: &SessionKey| run_command(host, key, route, line, caller);
    if mid_turn {
        let reply = run(key).unwrap_or_else(|message| ServerMsg::Error { message });
        return (reply, Vec::new());
    }
    slot(host, key, run)
}

fn run_command(
    host: &Host,
    key: &SessionKey,
    route: Route,
    line: &str,
    caller: &Caller,
) -> Result<ServerMsg, String> {
    let open = host
        .sessions
        .get(key)
        .ok_or_else(|| format!("{key} is not open"))?;
    let live = matches!(
        &route,
        Route::ThreadOp {
            op: Ok(ThreadOp::Ls { .. }),
            ..
        }
    )
    .then(|| live_snapshot(host))
    .transpose()?;
    let record = CommandRecord::for_route(&route, line);
    let typed = TypedCommand {
        monitor: &open.session.core,
        remote: caller.remote,
        store: &open.store,
        thread: match key {
            SessionKey::Main => None,
            SessionKey::Thread(id) => Some(id),
        },
        live: live.as_ref(),
        width: caller.width,
        links: caller.links,
        line,
    };
    let mut out = Vec::new();
    let output = run_typed(route, &typed, &mut out, || {
        open.session.refresh();
    })
    .map_err(|error| error.to_string())?;
    if let Some(row) = output.and_then(|output| record.row(&output)) {
        append_row(&Store::new(open.store.clone()), &row);
    }
    Ok(fitting(screen(&out)))
}

fn screen(out: &[u8]) -> ServerMsg {
    let styled = String::from_utf8_lossy(out).trim_end().to_string();
    ServerMsg::Screen(WireScreen {
        text: strip_ansi(&styled),
        styled,
        title: None,
    })
}

fn fitting(reply: ServerMsg) -> ServerMsg {
    let length = encode_frame(u64::MAX, &reply).len();
    if length <= MAX_FRAME_BYTES {
        return reply;
    }
    ServerMsg::Error {
        message: format!(
            "{length} byte command reply is over the {MAX_FRAME_BYTES} byte frame limit"
        ),
    }
}

#[cfg(test)]
mod hyperlink_tests {
    use super::screen;
    use crate::highlight::Highlighter;
    use crate::markdown::MarkdownTheme;
    use crate::render::{render_markdown, RenderContext, Viewport};
    use ralph_core::program_status::MarkdownLinks;
    use ralph_server::chat::serve_proto::ServerMsg;

    #[test]
    fn command_screen_preserves_links_only_in_styled_output() {
        let highlighter = Highlighter::new();
        let theme = MarkdownTheme::default();
        for links in [MarkdownLinks::Visible, MarkdownLinks::Rex] {
            let ctx = RenderContext::terminal(&highlighter)
                .with_viewport(Viewport::fixed(80, 24))
                .with_links(links);
            let rendered = render_markdown(&ctx, "[docs](https://example.com)", &theme);
            let ServerMsg::Screen(screen) = screen(rendered.as_bytes()) else {
                panic!("screen");
            };
            assert_eq!(
                screen.styled.contains("\x1b]8;id="),
                links == MarkdownLinks::Rex
            );
            assert!(!screen.text.contains('\x1b'));
            assert_eq!(
                screen.text.contains("https://example.com"),
                links == MarkdownLinks::Visible
            );
            assert_eq!(screen.for_terminal(true), screen.styled);
            assert_eq!(screen.for_terminal(false), screen.text);
        }
    }
}
