use super::ask::Wire;
use super::clients::write_frame;
use super::inbox::read_selection;
use super::open::OpenSession;
use super::Host;
use crate::chat::hold::{check_inbox, Held};
use crate::signal;
use ralph_core::chat_hold::{hold_targets, HoldCheck, HoldFilter};
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_status::{route_input, Route};
use ralph_core::inbox::{Pick, Selection};
use ralph_server::chat::port::SessionPort;
use ralph_server::chat::send_it::Screen;
use ralph_server::chat::serve_proto::ServerMsg;
use ralph_server::warn::warn;
use std::io::{self, BufReader};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const HOLD_POLL: Duration = Duration::from_millis(50);

pub(super) fn wait_held(
    stop: impl Fn() -> bool,
    mut check: impl FnMut() -> io::Result<HoldCheck>,
    mut pause: impl FnMut(),
) -> io::Result<Held> {
    loop {
        if stop() {
            return Ok(Held::Left);
        }
        match check()? {
            HoldCheck::Item(id) => return Ok(Held::Item(id)),
            HoldCheck::Ended => return Ok(Held::Ended),
            HoldCheck::Wait => pause(),
        }
    }
}

pub(super) fn wait_for(open: &OpenSession, filter: &HoldFilter, stop: impl Fn() -> bool) -> Held {
    let monitor = &open.session.core;
    monitor.set_hold(Some(filter.clone()));
    open.set_idle(true);
    let waited = wait_held(
        stop,
        || {
            monitor.refresh(false);
            let mut status = monitor.status();
            status.hold = Some(filter.clone());
            check_inbox(monitor, filter, &status)
        },
        || thread::sleep(HOLD_POLL),
    );
    open.set_idle(false);
    monitor.set_hold(None);
    waited.unwrap_or_else(|error| {
        warn(format!("/hold cannot read the inbox ledger: {error}"));
        Held::Left
    })
}

fn left_or_speaks(reader: &BufReader<UnixStream>) -> bool {
    let mut byte = [0_u8];
    let peeked = unsafe {
        libc::recv(
            reader.get_ref().as_raw_fd(),
            byte.as_mut_ptr().cast(),
            byte.len(),
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    let quiet = peeked < 0
        && matches!(
            io::Error::last_os_error().kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
        );
    !quiet || !reader.buffer().is_empty()
}

pub(super) fn hold(
    host: &Host,
    key: &SessionKey,
    line: &str,
    wire: &mut Wire,
) -> Result<ServerMsg, String> {
    let open = host
        .sessions
        .get(key)
        .ok_or_else(|| format!("{key} is not open"))?;
    let cancel = open.begin_ask();
    open.session.refresh();
    let targets = hold_targets(&open.session.status());
    let Route::Hold(filter) = route_input(line, 0, &open.empty, &targets) else {
        let line = line.trim();
        return Err(format!(
            "{line}: not every name is listed; not held, not sent"
        ));
    };
    let label = filter.label();
    let text = format!("holding for {label}; Ctrl-C ends the hold");
    write_frame(wire.writer, wire.id, &ServerMsg::Notice { text }).map_err(|e| e.to_string())?;
    let stop = || {
        cancel.is_cancelled()
            || host.stop.load(Ordering::SeqCst)
            || signal::is_terminated()
            || left_or_speaks(wire.reader)
    };
    let held = wait_for(&open, &filter, stop);
    open.set_idle(true);
    let text = match held {
        Held::Item(id) if !stop() => {
            open.sink.bind(wire.id, Arc::clone(wire.writer));
            let reply = read_selection(&open, Selection::One(Pick::Id(id)), &cancel, wire);
            open.sink.unbind();
            return reply;
        }
        Held::Ended => format!("{label} exited; no report is pending"),
        _ => "hold ended; no turn ran".to_string(),
    };
    Ok(ServerMsg::Screen(Screen::text(text).into()))
}
