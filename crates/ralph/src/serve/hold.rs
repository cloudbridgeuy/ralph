use super::ask::Wire;
use super::clients::write_frame;
use super::inbox::read_selection;
use super::open::OpenSession;
use super::Host;
use crate::chat::hold::{check_inbox, Held};
use crate::chat::hold_progress::Collector;
use crate::signal;
use ralph_core::chat_hold::{hold_targets, HoldCheck, HoldFilter};
use ralph_core::chat_hold_progress::HoldProgress;
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_socket::MAX_FRAME_BYTES;
use ralph_core::chat_status::{route_input, Route};
use ralph_core::inbox::{Pick, Selection};
use ralph_server::chat::monitor::RefreshScope;
use ralph_server::chat::port::SessionPort;
use ralph_server::chat::send_it::Screen;
use ralph_server::chat::serve_proto::{encode_frame, ServerMsg};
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
    wait_for_with(open, filter, stop, || Ok(())).unwrap_or_else(|error| {
        warn(format!("/hold cannot read the inbox ledger: {error}"));
        Held::Left
    })
}

fn wait_for_with(
    open: &OpenSession,
    filter: &HoldFilter,
    stop: impl Fn() -> bool,
    mut tick: impl FnMut() -> io::Result<()>,
) -> io::Result<Held> {
    let monitor = &open.session.core;
    monitor.set_hold(Some(filter.clone()));
    open.set_idle(true);
    let waited = wait_held(
        stop,
        || {
            tick()?;
            monitor.refresh(RefreshScope::Fast);
            let mut status = monitor.status();
            status.hold = Some(filter.clone());
            check_inbox(monitor, filter, &status)
        },
        || thread::sleep(HOLD_POLL),
    );
    open.set_idle(false);
    monitor.set_hold(None);
    waited
}

fn send_snapshot(
    wire: &Wire,
    workers: Vec<HoldProgress>,
    last: &mut Option<Vec<HoldProgress>>,
) -> io::Result<()> {
    if last.as_ref() == Some(&workers) {
        return Ok(());
    }
    let mut frame = ServerMsg::HoldProgress { workers };
    if encode_frame(wire.id, &frame).len() > MAX_FRAME_BYTES {
        if last.as_ref().is_some_and(Vec::is_empty) {
            return Ok(());
        }
        frame = ServerMsg::HoldProgress {
            workers: Vec::new(),
        };
    }
    write_frame(wire.writer, wire.id, &frame)?;
    if let ServerMsg::HoldProgress { workers } = frame {
        *last = Some(workers);
    }
    Ok(())
}

fn left_or_speaks(reader: &BufReader<UnixStream>) -> bool {
    let (mut byte, fd) = ([0_u8], reader.get_ref().as_raw_fd());
    let flags = libc::MSG_PEEK | libc::MSG_DONTWAIT;
    let peeked = unsafe { libc::recv(fd, byte.as_mut_ptr().cast(), 1, flags) };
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
    progress: bool,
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
    let held = if progress && open.session.core.hold_progress {
        let collector = Collector::new(&open.session.core.store_dir, &filter);
        let mut last = None;
        wait_for_with(&open, &filter, stop, || {
            if let Some(workers) = collector.latest() {
                send_snapshot(wire, workers, &mut last)?;
            }
            Ok(())
        })
    } else {
        Ok(wait_for(&open, &filter, stop))
    };
    open.set_idle(true);
    let held = held.map_err(|error| error.to_string())?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::worker::{parse_display_model, HarnessId, WorkerId};
    use std::sync::Mutex;

    #[test]
    fn failed_snapshot_keeps_the_last_successful_snapshot() {
        let (stream, peer) = UnixStream::pair().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let writer: super::super::clients::Writer = Arc::new(Mutex::new(stream));
        drop(peer);
        let wire = Wire {
            id: 7,
            reader: &mut reader,
            writer: &writer,
        };
        let mut last = None;
        let error = send_snapshot(&wire, Vec::new(), &mut last).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(last, None);
    }

    #[test]
    fn snapshots_send_changes_and_clear_on_overflow() {
        let (stream, _peer) = UnixStream::pair().unwrap();
        let mut reader = BufReader::new(stream);
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let writer: super::super::clients::Writer = bytes.clone();
        let wire = Wire {
            id: 7,
            reader: &mut reader,
            writer: &writer,
        };
        let mut last = None;
        let worker = HoldProgress {
            id: WorkerId::parse("W1").unwrap(),
            harness: HarnessId::Codex,
            model: None,
            activity: None,
            rebase: None,
            commits: None,
        };
        send_snapshot(&wire, vec![worker.clone()], &mut last).unwrap();
        send_snapshot(&wire, vec![worker.clone()], &mut last).unwrap();
        let large = HoldProgress {
            model: parse_display_model(&"x".repeat(MAX_FRAME_BYTES)),
            ..worker
        };
        send_snapshot(&wire, vec![large], &mut last).unwrap();
        let output = String::from_utf8(bytes.lock().unwrap().clone()).unwrap();
        let frames: Vec<_> = output
            .lines()
            .map(|line| ralph_server::chat::serve_proto::decode_frame::<ServerMsg>(line).unwrap())
            .collect();
        assert_eq!(frames.len(), 2);
        assert!(frames.iter().all(|frame| frame.id == 7));
        assert!(
            matches!(&frames[1].body, ServerMsg::HoldProgress { workers } if workers.is_empty())
        );
    }
}
