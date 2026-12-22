use super::ask::Wire;
use super::clients::write_frame;
use super::connection::{failed_turn, movable_slot, occupy, HOLD_MOVED};
use super::inbox::read_selection;
use super::liveness::{Contact, HoldProbe};
use super::open::OpenSession;
use super::Host;
use crate::chat::hold::{check_inbox, Held};
use crate::chat::hold_progress::Collector;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_hold::{hold_targets, HoldCheck, HoldFilter};
use ralph_core::chat_hold_progress::HoldProgress;
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_socket::MAX_FRAME_BYTES;
use ralph_core::chat_status::{route_input, Route};
use ralph_core::inbox::{Pick, Selection};
use ralph_core::serve_hold_seat::{
    Claim, HoldId, HoldSeat, Parked, ResumeNumber, Sitter, HOLD_REBIND_GRACE,
};
use ralph_core::serve_log::{ClientEvent, ClientNo, Scope, ServeEvent};
use ralph_core::serve_supervisor::Effect;
use ralph_server::chat::claim::fresh_hold_id;
use ralph_server::chat::monitor::RefreshScope;
use ralph_server::chat::port::SessionPort;
use ralph_server::chat::send_it::Screen;
use ralph_server::chat::serve_proto::{encode_frame, ServerMsg};
use ralph_server::watches::locked;
use std::cell::{Cell, RefCell};
use std::io;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const HOLD_POLL: Duration = Duration::from_millis(50);
const HOLD_ENDED: &str = "hold ended; no turn ran";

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
    wait_for_with(open, filter, stop, || ()).unwrap_or_else(|_| {
        open.warn("/hold cannot read the inbox ledger");
        Held::Left
    })
}

fn wait_for_with(
    open: &OpenSession,
    filter: &HoldFilter,
    stop: impl Fn() -> bool,
    mut tick: impl FnMut(),
) -> io::Result<Held> {
    let monitor = &open.session.core;
    monitor.set_hold(Some(filter.clone()));
    open.set_idle(true);
    let waited = wait_held(
        stop,
        || {
            tick();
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

pub(super) struct HoldJob {
    filter: HoldFilter,
    progress: bool,
    cancel: CancelToken,
}

type Seated = (HoldId, Sitter);

pub(super) fn hold(
    host: &Host,
    key: &SessionKey,
    line: &str,
    progress: bool,
    wire: &mut Wire,
) -> (ServerMsg, Vec<Effect>) {
    movable_slot(host, key, |key| {
        match begin(host, key, line, progress, wire) {
            Ok((open, job, seated)) => keep(host, &open, job, seated, wire),
            Err(message) => Some(Err(message)),
        }
    })
}

fn begin(
    host: &Host,
    key: &SessionKey,
    line: &str,
    progress: bool,
    wire: &Wire,
) -> Result<(Arc<OpenSession>, HoldJob, Seated), String> {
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
    let id = fresh_hold_id().map_err(|error| error.to_string())?;
    let label = filter.label();
    let text = format!("holding for {label}; Ctrl-C ends the hold");
    write_frame(wire.writer, 0, &ServerMsg::Notice { text }).map_err(|e| e.to_string())?;
    let sitter = locked(&open.seat).sit(id);
    trace(wire.reader.trace(), ClientEvent::HoldStarted);
    let job = HoldJob {
        filter,
        progress,
        cancel,
    };
    Ok((open, job, (id, sitter)))
}

pub(super) fn resume(
    host: &Host,
    key: &SessionKey,
    (id, number): (HoldId, ResumeNumber),
    wire: &mut Wire,
) -> (ServerMsg, Vec<Effect>) {
    let Some(open) = host.sessions.get(key) else {
        let message = format!("{key} is not open");
        return (ServerMsg::Error { message }, Vec::new());
    };
    let reply = match take(&open.seat, id, number, || thread::sleep(HOLD_POLL)) {
        Claim::Taken(job, sitter) => {
            trace(wire.reader.trace(), ClientEvent::HoldResumed);
            return occupy(
                host,
                key.clone(),
                |_| keep(host, &open, job, (id, sitter), wire),
                || unless_moved(&open.seat, sitter),
            );
        }
        Claim::Moved => ServerMsg::Error {
            message: HOLD_MOVED.to_string(),
        },
        Claim::Gone(report) => ServerMsg::HoldGone { report },
    };
    (reply, Vec::new())
}

fn take<J>(
    seat: &Mutex<HoldSeat<J>>,
    id: HoldId,
    number: ResumeNumber,
    mut pause: impl FnMut(),
) -> Claim<J> {
    loop {
        let claim = locked(seat).claim(id, number);
        match claim {
            Some(settled) => return settled,
            None => pause(),
        }
    }
}

fn keep(
    host: &Host,
    open: &OpenSession,
    job: HoldJob,
    seated: Seated,
    wire: &mut Wire,
) -> Option<Result<ServerMsg, String>> {
    let cancel = job.cancel.clone();
    let stop = || cancel.is_cancelled() || host.draining();
    let identity = wire.reader.trace();
    let attend = |job: &HoldJob| attend(host, open, job, seated, wire);
    keep_seat_observed(&open.seat, (seated.1, identity), job, attend, stop)
}

fn trace(identity: Option<(super::ServeLog, u64)>, event: ClientEvent) {
    if let Some((log, client)) = identity {
        log.emit(Scope::Client(ClientNo(client)), ServeEvent::Client(event));
    }
}

pub(super) fn unless_moved<J>(
    seat: &Mutex<HoldSeat<J>>,
    sitter: Sitter,
) -> Option<Result<ServerMsg, String>> {
    locked(seat).leave(sitter).then(failed_turn).flatten()
}

struct SeatLease<'a, J> {
    seat: &'a Mutex<HoldSeat<J>>,
    sitter: Sitter,
}

impl<J> Drop for SeatLease<'_, J> {
    fn drop(&mut self) {
        locked(self.seat).leave(self.sitter);
    }
}

#[cfg(test)]
fn keep_seat<J>(
    seat: &Mutex<HoldSeat<J>>,
    sitter: Sitter,
    job: J,
    attend: impl FnOnce(&J) -> Option<Result<ServerMsg, String>>,
    stop: impl Fn() -> bool,
) -> Option<Result<ServerMsg, String>> {
    keep_seat_observed(seat, (sitter, None), job, attend, stop)
}

fn keep_seat_observed<J>(
    seat: &Mutex<HoldSeat<J>>,
    (sitter, identity): (Sitter, Option<(super::ServeLog, u64)>),
    job: J,
    attend: impl FnOnce(&J) -> Option<Result<ServerMsg, String>>,
    stop: impl Fn() -> bool,
) -> Option<Result<ServerMsg, String>> {
    let _lease = SeatLease { seat, sitter };
    if let Some(reply) = attend(&job) {
        if locked(seat).leave(sitter) {
            trace(identity, ClientEvent::HoldEnded);
        }
        return Some(reply);
    }
    let parked = {
        let mut seat = locked(seat);
        let now = Instant::now();
        seat.park(sitter, job, now + HOLD_REBIND_GRACE);
        seat.parked(sitter, now) == Parked::Wait
    };
    if parked {
        trace(identity, ClientEvent::HoldParked);
    }
    let ended = wait_parked(seat, sitter, stop, Instant::now, || {
        thread::sleep(HOLD_POLL)
    });
    if ended {
        trace(identity, ClientEvent::HoldEnded);
    }
    ended.then(|| Ok(ServerMsg::Screen(Screen::text(HOLD_ENDED).into())))
}

fn wait_parked<J>(
    seat: &Mutex<HoldSeat<J>>,
    sitter: Sitter,
    stop: impl Fn() -> bool,
    mut now: impl FnMut() -> Instant,
    mut pause: impl FnMut(),
) -> bool {
    loop {
        if stop() {
            return locked(seat).leave(sitter);
        }
        let parked = locked(seat).parked(sitter, now());
        match parked {
            Parked::Wait => pause(),
            Parked::Moved => return false,
            Parked::Expired => return true,
        }
    }
}

fn attend(
    host: &Host,
    open: &OpenSession,
    job: &HoldJob,
    (hold_id, sitter): Seated,
    wire: &mut Wire,
) -> Option<Result<ServerMsg, String>> {
    let HoldJob { filter, cancel, .. } = job;
    let contact = Cell::new(Contact::Up);
    if write_frame(wire.writer, wire.id, &ServerMsg::Holding { hold_id }).is_err() {
        contact.set(Contact::Gone);
    }
    let probe = HoldProbe::new(wire.timeout);
    let probe = RefCell::new(probe);
    let wire_cell = RefCell::new(wire);
    let look = || {
        contact.set(match contact.get() {
            _ if cancel.is_cancelled() || host.draining() => Contact::Ended,
            Contact::Up if locked(&open.seat).wanted(sitter) => Contact::Gone,
            Contact::Up => probe.borrow_mut().check(&mut wire_cell.borrow_mut()),
            lost => lost,
        });
        contact.get()
    };
    let stop = || look() != Contact::Up;
    let held = if job.progress && open.session.core.hold_progress {
        let collector = Collector::new(&open.session.core.store_dir, filter);
        let mut last = None;
        wait_for_with(open, filter, stop, || {
            let sent = collector.latest().map_or(Ok(()), |workers| {
                send_snapshot(&wire_cell.borrow(), workers, &mut last)
            });
            if sent.is_err() {
                contact.set(Contact::Gone);
            }
        })
    } else {
        Ok(wait_for(open, filter, stop))
    };
    open.set_idle(true);
    let seen = look();
    let wire = wire_cell.into_inner();
    let text = match held {
        _ if seen == Contact::Gone => return None,
        Err(error) => return Some(Err(error.to_string())),
        Ok(Held::Item(id)) if seen == Contact::Up => {
            open.sink.bind(wire.id, Arc::clone(wire.writer));
            let selection = Selection::One(Pick::Id(id));
            let reply = read_selection(open, selection, cancel, wire, || {
                locked(&open.seat).start_turn(sitter);
            });
            open.sink.unbind();
            return Some(reply);
        }
        Ok(Held::Ended) => format!("{} exited; no report is pending", filter.label()),
        Ok(_) => HOLD_ENDED.to_string(),
    };
    Some(Ok(ServerMsg::Screen(Screen::text(text).into())))
}

#[cfg(test)]
mod tests {
    use super::super::connection::release;
    use super::super::sink::SocketSink;
    use super::*;
    use ralph_core::serve_hold_seat::HoldReport;
    use ralph_core::serve_supervisor::{Input, Supervisor};
    use ralph_core::worker::{parse_display_model, HarnessId, WorkerId};
    use ralph_server::chat::serve_stream::ServeStream;
    use std::io::BufReader;
    use std::os::unix::net::UnixStream;

    #[test]
    fn failed_snapshot_keeps_the_last_successful_snapshot() {
        let (stream, _peer) = UnixStream::pair().unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let mut reader = BufReader::new(ServeStream::from(stream.try_clone().unwrap()));
        let writer: super::super::clients::Writer = Arc::new(Mutex::new(stream));
        let wire = Wire {
            id: 7,
            reader: &mut reader,
            writer: &writer,
            timeout: Duration::from_secs(15),
        };
        let mut last = None;
        let error = send_snapshot(&wire, Vec::new(), &mut last).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(last, None);
    }

    #[test]
    fn snapshots_send_changes_and_clear_on_overflow() {
        let (stream, _peer) = UnixStream::pair().unwrap();
        let mut reader = BufReader::new(ServeStream::from(stream));
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let writer: super::super::clients::Writer = bytes.clone();
        let wire = Wire {
            id: 7,
            reader: &mut reader,
            writer: &writer,
            timeout: Duration::from_secs(15),
        };
        let mut last = None;
        let worker = HoldProgress {
            id: WorkerId::parse("W1").unwrap(),
            harness: HarnessId::Codex,
            model: None,
            activity: None,
            rebase: None,
            commits: None,
            status: None,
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

    #[test]
    fn a_cancelled_sitter_that_was_moved_does_not_free_the_slot() {
        let (_dir, host) = test_host();
        let (reply, _) = movable_slot(&host, &SessionKey::Main, |_| {
            let seat = Mutex::new(HoldSeat::default());
            let id = HoldId(std::num::NonZeroU64::MIN);
            let sitter = locked(&seat).sit(id);
            locked(&seat).park(sitter, (), Instant::now() + HOLD_REBIND_GRACE);
            let moved_after_the_cancel = || {
                assert!(matches!(
                    take(&seat, id, ResumeNumber(1), || ()),
                    Claim::Taken(..)
                ));
                true
            };
            wait_parked(&seat, sitter, moved_after_the_cancel, Instant::now, || ())
                .then_some(Ok(ServerMsg::TurnDone))
        });
        assert!(matches!(reply, ServerMsg::Error { message } if message == HOLD_MOVED));
        assert!(!is_free(&host));
    }

    #[test]
    fn a_moved_hold_does_not_end_the_new_turns_log() {
        let (_dir, host) = test_host();
        let sink = SocketSink::default();
        sink.start(7, "the report turn of the new owner");
        let (reply, after) = release(&host, SessionKey::Main, Some(&sink), None);
        assert!(matches!(reply, ServerMsg::Error { message } if message == HOLD_MOVED));
        assert!(after.is_empty());
        assert!(sink.recording().is_some_and(|log| log.runs(7)));
    }

    fn test_host() -> (tempfile::TempDir, Host) {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::over(dir.path().to_path_buf(), Supervisor::start().0);
        (dir, host)
    }

    fn is_free(host: &Host) -> bool {
        let effects = locked(&host.supervisor).step(Input::Send(SessionKey::Main));
        effects.contains(&Effect::Run(SessionKey::Main))
    }

    #[test]
    fn an_abandoned_hold_keeps_the_slot_for_the_grace_time_and_then_frees_it() {
        let (_dir, host) = test_host();
        let start = Instant::now();
        let waited = Cell::new(Duration::ZERO);
        let (reply, _) = movable_slot(&host, &SessionKey::Main, |_| {
            let seat = Mutex::new(HoldSeat::default());
            let sitter = locked(&seat).sit(HoldId(std::num::NonZeroU64::MIN));
            locked(&seat).park(sitter, (), start + HOLD_REBIND_GRACE);
            let pause = || {
                assert!(!is_free(&host));
                waited.set(waited.get() + Duration::from_secs(1));
            };
            wait_parked(&seat, sitter, || false, || start + waited.get(), pause)
                .then_some(Ok(ServerMsg::TurnDone))
        });
        assert_eq!(waited.get(), HOLD_REBIND_GRACE);
        assert!(matches!(reply, ServerMsg::TurnDone));
        assert!(is_free(&host));
    }

    #[test]
    fn an_older_waiting_resume_stops_when_a_newer_one_asks() {
        let seat = Mutex::new(HoldSeat::<()>::default());
        let id = HoldId(std::num::NonZeroU64::MIN);
        locked(&seat).sit(id);
        let newer_asks = || {
            let newer = locked(&seat).claim(id, ResumeNumber(2));
            assert_eq!(newer, None);
        };
        assert_eq!(take(&seat, id, ResumeNumber(1), newer_asks), Claim::Moved);
    }

    #[test]
    fn a_first_resume_handled_after_the_second_is_refused() {
        let seat = Mutex::new(HoldSeat::default());
        let id = HoldId(std::num::NonZeroU64::MIN);
        let first = locked(&seat).sit(id);
        let late_resume_asks = || {
            let late = take(&seat, id, ResumeNumber(1), || ());
            assert_eq!(late, Claim::Moved);
            locked(&seat).park(first, (), Instant::now() + HOLD_REBIND_GRACE);
        };
        let live = take(&seat, id, ResumeNumber(2), late_resume_asks);
        assert!(matches!(live, Claim::Taken(..)), "{live:?}");
    }

    #[test]
    fn a_taken_hold_still_refuses_an_older_resume() {
        let seat = Mutex::new(HoldSeat::default());
        let id = HoldId(std::num::NonZeroU64::MIN);
        let first = locked(&seat).sit(id);
        locked(&seat).park(first, (), Instant::now() + HOLD_REBIND_GRACE);
        let live = take(&seat, id, ResumeNumber(2), || ());
        let late = take(&seat, id, ResumeNumber(1), || ());
        assert_eq!(late, Claim::Moved);
        assert!(matches!(live, Claim::Taken((), owner) if !locked(&seat).wanted(owner)));
    }

    #[test]
    fn a_new_hold_counts_its_resumes_from_one_again() {
        let seat = Mutex::new(HoldSeat::default());
        for (id, number) in [(7, 2), (8, 1)] {
            let id = HoldId(std::num::NonZeroU64::new(id).unwrap());
            let sitter = locked(&seat).sit(id);
            locked(&seat).park(sitter, (), Instant::now() + HOLD_REBIND_GRACE);
            let Claim::Taken((), owner) = take(&seat, id, ResumeNumber(number), || ()) else {
                panic!("resume {number} was refused");
            };
            locked(&seat).leave(owner);
        }
    }

    #[test]
    fn a_resume_that_waits_at_a_stop_hears_that_the_report_turn_started() {
        let seat = Mutex::new(HoldSeat::<()>::default());
        let id = HoldId(std::num::NonZeroU64::MIN);
        let reader = locked(&seat).sit(id);
        let the_turn_starts_at_the_stop = || {
            locked(&seat).start_turn(reader);
        };
        let told = take(&seat, id, ResumeNumber(1), the_turn_starts_at_the_stop);
        assert_eq!(told, Claim::Gone(HoldReport::Read));
    }

    #[test]
    fn a_waiting_resume_ends_when_the_old_thread_leaves_or_parks() {
        let id = HoldId(std::num::NonZeroU64::MIN);
        let seat = Mutex::new(HoldSeat::<()>::default());
        let old = locked(&seat).sit(id);
        let leave = || assert!(locked(&seat).leave(old));
        let told = take(&seat, id, ResumeNumber(1), leave);
        assert_eq!(told, Claim::Gone(HoldReport::Kept));
        let old = locked(&seat).sit(id);
        let park = || locked(&seat).park(old, (), Instant::now());
        let told = take(&seat, id, ResumeNumber(1), park);
        assert!(matches!(told, Claim::Taken(..)), "{told:?}");
    }

    fn crash(seat: &Mutex<HoldSeat<()>>, sitter: Sitter, before: impl FnOnce() + Send) {
        let attend = |(): &()| {
            before();
            panic!("the old thread crashed");
        };
        let old = thread::scope(|scope| {
            scope
                .spawn(|| keep_seat(seat, sitter, (), attend, || false))
                .join()
        });
        assert!(old.is_err());
    }

    fn told_soon(seat: &Mutex<HoldSeat<()>>, id: HoldId) -> Claim<()> {
        let polls = Cell::new(0);
        take(seat, id, ResumeNumber(2), || {
            polls.set(polls.get() + 1);
            assert!(polls.get() < 100, "the resume still waits");
        })
    }

    #[test]
    fn a_crash_of_the_old_thread_ends_the_wait_of_a_resume() {
        let seat = Mutex::new(HoldSeat::default());
        let id = HoldId(std::num::NonZeroU64::MIN);
        let sitter = locked(&seat).sit(id);
        crash(&seat, sitter, || {
            assert_eq!(locked(&seat).claim(id, ResumeNumber(1)), None);
        });
        assert_eq!(told_soon(&seat, id), Claim::Gone(HoldReport::Kept));
    }

    #[test]
    fn a_crash_with_the_seat_locked_ends_the_wait_of_a_resume() {
        let seat = Mutex::new(HoldSeat::default());
        let id = HoldId(std::num::NonZeroU64::MIN);
        let sitter = locked(&seat).sit(id);
        crash(&seat, sitter, || {
            let _held = locked(&seat);
            panic!("the seat is locked");
        });
        assert!(seat.is_poisoned());
        assert_eq!(told_soon(&seat, id), Claim::Gone(HoldReport::Kept));
    }

    #[test]
    fn a_crash_after_the_hold_moved_does_not_release_it() {
        let seat = Mutex::new(HoldSeat::default());
        let id = HoldId(std::num::NonZeroU64::MIN);
        let sitter = locked(&seat).sit(id);
        crash(&seat, sitter, || {
            locked(&seat).park(sitter, (), Instant::now() + HOLD_REBIND_GRACE);
            assert!(matches!(told_soon(&seat, id), Claim::Taken(..)));
        });
        assert_eq!(locked(&seat).claim(id, ResumeNumber(3)), None);
    }

    #[test]
    fn a_crash_in_the_report_turn_keeps_the_record_that_it_was_read() {
        let seat = Mutex::new(HoldSeat::default());
        let id = HoldId(std::num::NonZeroU64::MIN);
        let sitter = locked(&seat).sit(id);
        crash(&seat, sitter, || locked(&seat).start_turn(sitter));
        assert_eq!(told_soon(&seat, id), Claim::Gone(HoldReport::Read));
    }

    #[test]
    fn a_thread_that_lost_its_hold_does_not_free_the_slot() {
        let (_dir, host) = test_host();
        let (reply, _) = movable_slot(&host, &SessionKey::Main, |_| {
            let seat = Mutex::new(HoldSeat::default());
            let id = HoldId(std::num::NonZeroU64::MIN);
            let sitter = locked(&seat).sit(id);
            locked(&seat).park(sitter, (), Instant::now() + HOLD_REBIND_GRACE);
            assert!(matches!(
                take(&seat, id, ResumeNumber(1), || ()),
                Claim::Taken(..)
            ));
            wait_parked(&seat, sitter, || false, Instant::now, || ())
                .then_some(Ok(ServerMsg::TurnDone))
        });
        assert!(matches!(reply, ServerMsg::Error { message } if message.contains("moved")));
        assert!(!is_free(&host));
    }
}
