use super::ask::Wire;
use super::connection::run_turn;
use super::open::OpenSession;
use super::turn_end::finish;
use super::Host;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_memory::Trigger;
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_runs::not_served;
use ralph_core::chat_socket::MAX_FRAME_BYTES;
use ralph_core::chat_status::{route_input, Route};
use ralph_core::inbox::{unread_turn, Selection, UnreadTurn};
use ralph_core::inbox_history::Fate;
use ralph_core::worker::Report;
use ralph_server::chat::port::{SessionPort, TurnCall};
use ralph_server::chat::send_it::Screen;
use ralph_server::chat::serve_proto::{ServerMsg, WireReport};
use std::collections::BTreeSet;
use std::io;
use std::sync::Arc;

const SHOWN_CHARS: usize = MAX_FRAME_BYTES / 32;

pub(super) struct Taken {
    pub(super) reports: Vec<Report>,
    pub(super) unread: UnreadTurn,
}

pub(super) fn take_reports(
    open: &OpenSession,
    selection: Selection,
) -> io::Result<Result<Taken, String>> {
    let reports = open.session.core.drain(selection, Fate::Sent)?;
    Ok(unread_turn(selection, &reports).map(|unread| Taken { reports, unread }))
}

pub(super) fn show_reports(open: &OpenSession, reports: &[Report]) {
    for report in reports {
        let report = WireReport {
            text: report.text.chars().take(SHOWN_CHARS).collect(),
            ..report.clone().into()
        };
        open.sink.record(ServerMsg::Report { report });
    }
}

pub(super) fn read_inbox(
    host: &Host,
    key: &SessionKey,
    line: &str,
    wire: &mut Wire,
) -> Result<ServerMsg, String> {
    let open = host
        .sessions
        .get(key)
        .ok_or_else(|| format!("{key} is not open"))?;
    open.session.refresh();
    let unread = open.session.status().unread;
    match route_input(line, unread, &open.empty, &BTreeSet::new()) {
        Route::DropAllInbox => {
            let result = super::ask::asking(&open, wire, |ask| {
                crate::chat::drop_all(&open.session.core, ask)
            })
            .ok_or_else(|| "could not ask for confirmation".to_string())?
            .map_err(|error| error.to_string())?;
            open.session.refresh();
            Ok(ServerMsg::Screen(Screen::text(result).into()))
        }
        Route::ReadInbox(selection) => {
            open.sink.bind(wire.id, Arc::clone(wire.writer));
            let reply = read_selection(&open, selection, &open.begin_ask(), wire, || ());
            open.sink.unbind();
            reply
        }
        Route::Send(phrase) if line.trim().is_empty() => {
            run_turn(host, key, &phrase, wire, super::log::PromptKind::Other)
        }
        Route::Ignore => Ok(ServerMsg::Screen(Screen::text("").into())),
        _ => Err(not_served(line)),
    }
}

pub(super) fn read_selection(
    open: &OpenSession,
    selection: Selection,
    cancel: &CancelToken,
    wire: &mut Wire,
    started: impl FnOnce(),
) -> Result<ServerMsg, String> {
    let taken = take_reports(open, selection).map_err(|e| e.to_string())?;
    open.session.refresh();
    let Taken { reports, unread } = match taken {
        Ok(taken) => taken,
        Err(message) => return Ok(ServerMsg::Screen(Screen::text(message).into())),
    };
    let call = TurnCall {
        trigger: Trigger::Worker,
        logged: &unread.logged,
        sent: &unread.message,
    };
    open.sink.start(wire.id, &unread.message);
    started();
    show_reports(open, &reports);
    finish(
        open,
        open.turn_call(
            &call,
            None,
            cancel,
            (
                wire.reader.trace().map(|(_, number)| number),
                super::log::PromptKind::Other,
            ),
        ),
        wire,
    )
}
