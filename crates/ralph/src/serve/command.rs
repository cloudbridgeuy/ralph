use super::connection::slot;
use super::open::OpenSession;
use super::Host;
use crate::chat::thread_cmd::append_row;
use crate::frame::strip_ansi;
use ralph_core::chat_local::CommandRecord;
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_runs::{not_served, runs, Runs};
use ralph_core::chat_socket::MAX_FRAME_BYTES;
use ralph_core::chat_status::{route_input, EmptySubmit, Route};
use ralph_core::chat_thread::ThreadId;
use ralph_core::serve_supervisor::Effect;
use ralph_server::chat::memory::Store;
use ralph_server::chat::monitor::Monitor;
use ralph_server::chat::port::SessionPort;
use ralph_server::chat::serve_proto::{encode_frame, ServerMsg, WireScreen};
use std::collections::BTreeSet;
use std::path::Path;

pub(crate) struct TypedCommand<'a> {
    pub(crate) monitor: &'a Monitor,
    pub(crate) store: &'a Path,
    pub(crate) thread: Option<&'a ThreadId>,
    pub(crate) width: u16,
}

pub(super) fn command(
    host: &Host,
    key: &SessionKey,
    line: &str,
    width: u16,
) -> (ServerMsg, Vec<Effect>) {
    let route = route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new());
    if runs(&route) != Runs::Command {
        let message = not_served(line);
        return (ServerMsg::Error { message }, Vec::new());
    }
    let mid_turn = route.runs_mid_turn();
    let run = |key: &SessionKey| {
        let open = host
            .sessions
            .get(key)
            .ok_or_else(|| format!("{key} is not open"))?;
        run_command(&open, key, route, line, width)
    };
    if mid_turn {
        let reply = run(key).unwrap_or_else(|message| ServerMsg::Error { message });
        return (reply, Vec::new());
    }
    slot(host, key, run)
}

fn run_command(
    open: &OpenSession,
    key: &SessionKey,
    route: Route,
    line: &str,
    width: u16,
) -> Result<ServerMsg, String> {
    let record = CommandRecord::for_route(&route, line);
    let typed = TypedCommand {
        monitor: &open.session.core,
        store: &open.store,
        thread: match key {
            SessionKey::Main => None,
            SessionKey::Thread(id) => Some(id),
        },
        width,
    };
    let mut out = Vec::new();
    let output = typed
        .run(route, &mut out, || {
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
