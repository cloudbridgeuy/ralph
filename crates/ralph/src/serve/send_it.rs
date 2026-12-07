use super::ask::{ask_proposed, asks_after, Wire};
use super::open::OpenSession;
use crate::chat::hold::{check_inbox, Held};
use crate::chat::send_it::{
    brief_unread, dispatch_at, held_item, off_at, tick, took_over_at, worker_exited_at, Active,
    Driven, Show,
};
use ralph_core::cancel::CancelToken;
use ralph_core::chat_hold::{HoldCheck, HoldFilter};
use ralph_core::chat_memory::Trigger;
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_send_it::{Ended, Ticked, Trust};
use ralph_core::chat_status::Route;
use ralph_core::inbox::{unread_turn, InboxId, Selection};
use ralph_core::worker::Report;
use ralph_server::chat::monitor::Monitor;
use ralph_server::chat::port::{SessionPort, TurnCall};
use ralph_server::chat::send_it::{Screen, SendIt};
use ralph_server::chat::serve_proto::ServerMsg;
use ralph_server::chat::session::{At, PeerUid, Reply};
use ralph_server::chat::turn::TurnOutcome;
use ralph_server::warn::warn;
use std::collections::HashSet;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const RUN_ENDED: &str = "The send-it run ended.";
const HOLD_POLL: Duration = Duration::from_millis(50);

#[derive(Clone, Default)]
pub(super) struct RunControl {
    pub(super) cancel: CancelToken,
    off: Arc<AtomicBool>,
}

impl RunControl {
    pub(super) fn stop(&self) {
        self.off.store(true, Ordering::SeqCst);
        self.cancel.cancel();
    }

    fn is_off(&self) -> bool {
        self.off.load(Ordering::SeqCst)
    }
}

fn off_stop(
    send_it: &SendIt,
    monitor: &Monitor,
    control: &RunControl,
    active: &Active,
    show: Show,
) -> Option<Driven> {
    control
        .is_off()
        .then(|| off_at(send_it, monitor, active, show))
}

fn wait_held(
    control: &RunControl,
    mut check: impl FnMut() -> io::Result<HoldCheck>,
    mut pause: impl FnMut(),
) -> io::Result<Held> {
    loop {
        if control.cancel.is_cancelled() {
            return Ok(Held::Left);
        }
        match check()? {
            HoldCheck::Item(id) => return Ok(Held::Item(id)),
            HoldCheck::Ended => return Ok(Held::Ended),
            HoldCheck::Wait => pause(),
        }
    }
}

fn leave_hold(
    send_it: &SendIt,
    monitor: &Monitor,
    active: &Active,
    held: Held,
    show: Show,
) -> Driven {
    match held {
        Held::Ended => worker_exited_at(send_it, monitor, active, show),
        _ => took_over_at(send_it, monitor, active, show),
    }
}

#[derive(Default)]
pub(super) struct Shown(Option<(SessionKey, String)>);

impl Shown {
    pub(super) fn at(&self, key: &SessionKey, width: usize, peer_uid: PeerUid) -> At<'_> {
        At {
            shown_plan: self
                .0
                .as_ref()
                .filter(|(shown, _)| shown == key)
                .map(|(_, hash)| hash.as_str()),
            typed_at_prompt: true,
            width,
            peer_uid,
        }
    }

    pub(super) fn update(&mut self, key: &SessionKey, shown: Option<Option<String>>) {
        if let Some(hash) = shown {
            self.0 = hash.map(|hash| (key.clone(), hash));
        }
    }

    pub(super) fn screen(&mut self, key: &SessionKey, screen: Screen) -> ServerMsg {
        self.update(key, Some(screen.shown.clone()));
        ServerMsg::Screen(screen.into())
    }

    pub(super) fn reply(&mut self, key: &SessionKey, reply: Reply) -> ServerMsg {
        self.update(key, reply.shown);
        ServerMsg::Screen(reply.screen.into())
    }
}

pub(super) struct Turned {
    pub replied: bool,
    pub asked: bool,
    pub cost_usd: f64,
    pub unread: Vec<Report>,
    pub drained: Vec<Report>,
}

pub(super) fn tick_after(send_it: &SendIt, active: &Active, turned: &Turned) -> Ticked {
    let ended = Ended {
        file: None,
        trust: Trust::NONE,
        replied: turned.replied,
        asked: turned.asked,
        typed: false,
        queued: &[],
        cost_usd: turned.cost_usd,
        step_result: None,
        drained: &turned.drained,
        unread: &turned.unread,
        answered: &HashSet::new(),
        watched: None,
        refused: None,
    };
    tick(send_it, active, ended)
}

pub(super) trait RunHost {
    fn turn(&mut self, active: Active, line: String) -> Driven;
    fn hold(&mut self, active: Active, filter: HoldFilter) -> Driven;
}

pub(super) fn drive(host: &mut impl RunHost, first: Driven) -> Driven {
    let mut driven = first;
    loop {
        driven = match (driven.active.take(), driven.route.take()) {
            (Some(active), Some(Route::Send(line))) => host.turn(active, line),
            (Some(active), Some(Route::Hold(filter))) => host.hold(active, filter),
            _ => return driven,
        };
    }
}

struct Live<'a, 'w> {
    open: &'a OpenSession,
    wire: &'a mut Wire<'w>,
    show: Show,
    control: RunControl,
}

impl Live<'_, '_> {
    fn converse(&mut self, active: Active, call: &TurnCall, drained: Vec<Report>) -> Driven {
        let session = &self.open.session;
        if let Some(driven) = off_stop(
            &session.send_it,
            &session.core,
            &self.control,
            &active,
            self.show,
        ) {
            return driven;
        }
        let outcome = self.open.turn_call(call, &self.control.cancel);
        if let Some(driven) = off_stop(
            &session.send_it,
            &session.core,
            &self.control,
            &active,
            self.show,
        ) {
            return driven;
        }
        if let Err(error) = &outcome {
            session.send_it.show(error);
        }
        let asked = asks_after(&outcome) && ask_proposed(self.open, self.wire);
        session.refresh();
        let turned = Turned {
            replied: matches!(outcome, Ok(TurnOutcome::Replied)),
            asked,
            cost_usd: session.take_cost().unwrap_or_default(),
            unread: session.unread(),
            drained,
        };
        let ticked = tick_after(&session.send_it, &active, &turned);
        dispatch_at(&session.send_it, ticked, &session.core, self.show)
    }

    fn deliver(&mut self, active: Active, id: InboxId, filter: HoldFilter) -> Driven {
        let session = &self.open.session;
        let mut sending = Some(active);
        let mut driven = match held_item(&session.send_it, &mut sending, id, &session.core) {
            Ok(driven) => driven,
            Err(error) => {
                session.send_it.show(error);
                return sending.map_or_else(Driven::default, |active| {
                    took_over_at(&session.send_it, &session.core, &active, self.show)
                });
            }
        };
        match (driven.route.take(), sending.take()) {
            (Some(Route::ReadInbox(selection)), Some(active)) => {
                self.read_inbox(active, selection, filter)
            }
            (route, active) => {
                driven.route = route;
                driven.active = active;
                driven
            }
        }
    }

    fn read_inbox(&mut self, active: Active, selection: Selection, filter: HoldFilter) -> Driven {
        let session = &self.open.session;
        let send_it = &session.send_it;
        let drained = match session.core.drain(selection) {
            Ok(drained) => drained,
            Err(error) => {
                send_it.show(error);
                return took_over_at(send_it, &session.core, &active, self.show);
            }
        };
        let unread = match unread_turn(selection, &drained) {
            Ok(unread) => unread,
            Err(message) => {
                send_it.show(message);
                return Driven {
                    active: Some(active),
                    route: Some(Route::Hold(filter)),
                    ..Driven::default()
                };
            }
        };
        for report in &drained {
            send_it.show(format!("{}: {}", report.from, report.text));
        }
        let mut sending = Some(active);
        let sent = brief_unread(send_it, &mut sending, unread.message);
        let call = TurnCall {
            trigger: Trigger::Worker,
            logged: &unread.logged,
            sent: &sent,
        };
        sending.map_or_else(Driven::default, |active| {
            self.converse(active, &call, drained)
        })
    }
}

fn step_call(line: &String) -> TurnCall<'_> {
    TurnCall {
        trigger: Trigger::SendIt,
        logged: std::slice::from_ref(line),
        sent: line,
    }
}

impl RunHost for Live<'_, '_> {
    fn turn(&mut self, active: Active, line: String) -> Driven {
        self.converse(active, &step_call(&line), Vec::new())
    }

    fn hold(&mut self, active: Active, filter: HoldFilter) -> Driven {
        let open = self.open;
        let monitor = &open.session.core;
        monitor.set_hold(Some(filter.clone()));
        open.set_idle(true);
        let waited = wait_held(
            &self.control,
            || {
                monitor.refresh(false);
                let mut status = monitor.status();
                status.hold = Some(filter.clone());
                check_inbox(monitor, &filter, &status)
            },
            || thread::sleep(HOLD_POLL),
        );
        open.set_idle(false);
        monitor.set_hold(None);
        let held = waited.unwrap_or_else(|error| {
            warn(format!("/hold cannot read the inbox ledger: {error}"));
            Held::Left
        });
        let send_it = &open.session.send_it;
        if let Some(driven) = off_stop(send_it, monitor, &self.control, &active, self.show) {
            return driven;
        }
        match held {
            Held::Item(id) => self.deliver(active, id, filter),
            held => leave_hold(send_it, monitor, &active, held, self.show),
        }
    }
}

pub(super) fn run(
    open: &OpenSession,
    started: Ticked,
    wire: &mut Wire,
    width: usize,
) -> (String, Option<String>) {
    let show = Show::Later(width);
    let first = dispatch_at(&open.session.send_it, started, &open.session.core, show);
    let control = open.begin_run();
    let mut live = Live {
        open,
        wire,
        show,
        control,
    };
    let ended = drive(&mut live, first);
    open.end_run();
    (
        ended.block.unwrap_or_else(|| RUN_ENDED.to_string()),
        ended.prefill,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::hold::Held;
    use crate::chat::send_it::tests::held::monitor;
    use crate::chat::send_it::tests::shared;
    use crate::serve::open::typed_call;
    use crate::serve::sink::SocketSink;
    use ralph_core::chat_hold::HoldCheck;
    use ralph_core::chat_send_it::{Limits, Next, Seen, StopReason, VerifyMode};
    use ralph_core::chat_socket::{SocketRequest, SocketResponse};
    use ralph_core::inbox::InboxId;
    use ralph_core::turn_event::{TurnEvent, TurnSink};
    use ralph_server::chat::send_it::SendIt;
    use ralph_server::chat::session::PeerUid;
    use ralph_server::chat::socket::serve::respond;
    use serde_json::{json, Value};
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::io::{self, Write};
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    const LIMITS: Limits = Limits {
        max_turns: 3,
        max_usd: 1.0,
        verify: VerifyMode::Off,
    };

    fn proposed(dir: &Path) -> SendIt {
        let send_it = SendIt::new(dir, LIMITS, Arc::new(|_| {})).unwrap();
        send_it
            .propose(&json!({
                "goal": "ship GUZ-1",
                "steps": [{"do": "run the checks", "criterion": {"kind": "check_passes", "command": "cargo xtask lint"}}]
            }))
            .unwrap();
        send_it
    }

    fn go(send_it: &SendIt, shown: &Shown) -> bool {
        let seen = Seen {
            last: &HashMap::new(),
            running: &[],
        };
        let at = shown.at(&SessionKey::Main, 80, PeerUid(4242));
        send_it.go(&at, &seen).1.is_some()
    }

    #[test]
    fn a_go_for_a_plan_this_connection_never_saw_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let send_it = proposed(dir.path());
        assert!(!go(&send_it, &Shown::default()));
        assert_eq!(send_it.load().unwrap().unwrap().approved, None);
    }

    #[test]
    fn a_second_same_uid_connection_can_go_after_it_shows_the_plan() {
        let dir = tempfile::tempdir().unwrap();
        let send_it = proposed(dir.path());
        let first = Shown::default();
        let mut second = Shown::default();
        second.update(&SessionKey::Main, Some(send_it.status(80).shown));
        assert!(!go(&send_it, &first));
        assert!(go(&send_it, &second));
    }

    #[test]
    fn a_plan_shown_for_one_session_does_not_count_for_another() {
        let dir = tempfile::tempdir().unwrap();
        let send_it = proposed(dir.path());
        let mut shown = Shown::default();
        let side = SessionKey::Thread(ralph_core::chat_thread::ThreadId::parse("side").unwrap());
        shown.update(&side, Some(send_it.status(80).shown));
        assert!(!go(&send_it, &shown));
        shown.update(&SessionKey::Main, Some(send_it.status(80).shown));
        shown.update(&SessionKey::Main, Some(None));
        assert!(!go(&send_it, &shown));
    }

    fn running(send_it: &SendIt) -> Active {
        let mut shown = Shown::default();
        shown.update(&SessionKey::Main, Some(send_it.status(80).shown));
        let seen = Seen {
            last: &HashMap::new(),
            running: &[],
        };
        let at = shown.at(&SessionKey::Main, 80, PeerUid(4242));
        let ticked = send_it.go(&at, &seen).1.unwrap();
        Active {
            driving: ticked.driving,
            watched: None,
        }
    }

    fn proposed_to_watch(dir: &Path) -> SendIt {
        let send_it = SendIt::new(dir, LIMITS, Arc::new(|_| {})).unwrap();
        send_it
            .propose(&json!({
                "goal": "ship GUZ-1",
                "steps": [{"do": "fix it", "criterion": {"kind": "judge", "question": "fixed?"}}],
                "allowed": [{"kind": "watch"}]
            }))
            .unwrap();
        send_it
    }

    fn tool_in(
        call: TurnCall,
        send_it: &SendIt,
        dir: &Path,
        tool: &str,
        args: Value,
    ) -> SocketResponse {
        let shared = shared(dir, send_it.clone());
        shared.store.set_pending_turn(call.trigger).unwrap();
        let tool = tool.to_string();
        respond(&shared, &SocketRequest { tool, args })
    }

    fn watch_args() -> Value {
        json!({"id": "ci", "command": "true", "follow_up": "f"})
    }

    fn replied() -> Turned {
        Turned {
            replied: true,
            asked: false,
            cost_usd: 0.0,
            unread: Vec::new(),
            drained: Vec::new(),
        }
    }

    #[test]
    fn a_served_step_is_refused_a_command_its_plan_does_not_list() {
        let dir = tempfile::tempdir().unwrap();
        let send_it = proposed(dir.path());
        let active = running(&send_it);
        let line = "step".to_string();
        let got = tool_in(
            step_call(&line),
            &send_it,
            dir.path(),
            "watch",
            watch_args(),
        );
        assert_eq!(
            got.text,
            "The approved run does not allow `watch`. The run stops; ralph tells the person."
        );
        assert_eq!(
            tick_after(&send_it, &active, &replied()).next,
            Next::Stop(StopReason::Refused {
                tool: "watch".to_string()
            })
        );
    }

    #[test]
    fn a_served_judge_turn_records_its_step_result() {
        let dir = tempfile::tempdir().unwrap();
        let send_it = proposed_to_watch(dir.path());
        running(&send_it);
        let line = "judge".to_string();
        let args = json!({"met": true, "evidence": "fixed"});
        let got = tool_in(step_call(&line), &send_it, dir.path(), "step_result", args);
        assert!(!got.is_error, "{}", got.text);
    }

    #[test]
    fn go_forgets_a_refusal_an_earlier_run_left() {
        let dir = tempfile::tempdir().unwrap();
        let send_it = proposed(dir.path());
        running(&send_it);
        send_it.refuse("watch".to_string());
        let active = running(&send_it);
        assert_eq!(
            tick_after(&send_it, &active, &replied()).next,
            Next::Check("cargo xtask lint".to_string())
        );
    }

    #[test]
    fn a_served_step_may_use_a_command_its_plan_lists() {
        let dir = tempfile::tempdir().unwrap();
        let send_it = proposed_to_watch(dir.path());
        running(&send_it);
        let line = "step".to_string();
        let got = tool_in(
            step_call(&line),
            &send_it,
            dir.path(),
            "watch",
            watch_args(),
        );
        assert!(!got.is_error, "{}", got.text);
    }

    #[test]
    fn a_typed_line_keeps_the_persons_authority() {
        let dir = tempfile::tempdir().unwrap();
        let send_it = proposed(dir.path());
        running(&send_it);
        let line = "please watch".to_string();
        let got = tool_in(
            typed_call(&line),
            &send_it,
            dir.path(),
            "watch",
            watch_args(),
        );
        assert!(!got.is_error, "{}", got.text);
    }

    #[test]
    fn a_schedule_question_during_a_run_stops_the_run() {
        let dir = tempfile::tempdir().unwrap();
        let send_it = proposed(dir.path());
        let active = running(&send_it);
        let turned = |asked| Turned {
            replied: true,
            asked,
            cost_usd: 0.0,
            unread: Vec::new(),
            drained: Vec::new(),
        };
        assert_eq!(
            tick_after(&send_it, &active, &turned(true)).next,
            Next::Stop(StopReason::NeedsYou)
        );
        assert!(!matches!(
            tick_after(&send_it, &active, &turned(false)).next,
            Next::Stop(_)
        ));
    }

    struct Gone;

    impl Write for Gone {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct Script<'a> {
        sink: &'a SocketSink,
        active: Option<Active>,
        turns: usize,
    }

    impl RunHost for Script<'_> {
        fn turn(&mut self, active: Active, _line: String) -> Driven {
            self.sink.emit(TurnEvent::Idle);
            self.turns += 1;
            match self.turns {
                3 => Driven {
                    active: None,
                    route: None,
                    prefill: None,
                    block: Some("done".into()),
                },
                _ => Driven {
                    active: Some(active),
                    route: Some(Route::Send("next".into())),
                    prefill: None,
                    block: None,
                },
            }
        }

        fn hold(&mut self, _active: Active, _filter: HoldFilter) -> Driven {
            Driven {
                active: self.active.take(),
                route: None,
                prefill: None,
                block: Some("held".into()),
            }
        }
    }

    #[test]
    fn a_detached_client_does_not_end_the_run() {
        let dir = tempfile::tempdir().unwrap();
        let send_it = proposed(dir.path());
        let sink = SocketSink::default();
        sink.bind(1, Arc::new(Mutex::new(Gone)));
        let mut host = Script {
            sink: &sink,
            active: None,
            turns: 0,
        };
        let first = Driven {
            active: Some(running(&send_it)),
            route: Some(Route::Send("first".into())),
            prefill: None,
            block: None,
        };
        assert_eq!(drive(&mut host, first).block, Some("done".to_string()));
        assert_eq!(host.turns, 3);
    }

    #[test]
    fn a_hold_route_stops_the_run_with_its_block() {
        let dir = tempfile::tempdir().unwrap();
        let send_it = proposed(dir.path());
        let sink = SocketSink::default();
        let mut host = Script {
            sink: &sink,
            active: None,
            turns: 0,
        };
        let first = Driven {
            active: Some(running(&send_it)),
            route: Some(Route::Hold(HoldFilter::Source("w1".into()))),
            prefill: None,
            block: None,
        };
        assert_eq!(drive(&mut host, first).block, Some("held".to_string()));
        assert_eq!(host.turns, 0);
    }

    #[test]
    fn a_cancel_during_a_hold_takes_the_run_over() {
        let dir = tempfile::tempdir().unwrap();
        let send_it = proposed(dir.path());
        let active = running(&send_it);
        let control = RunControl::default();
        control.cancel.cancel();
        let held = wait_held(&control, || Ok(HoldCheck::Wait), || {}).unwrap();
        assert_eq!(held, Held::Left);
        let driven = leave_hold(
            &send_it,
            &monitor(dir.path()),
            &active,
            held,
            Show::Later(80),
        );
        assert!(driven.block.unwrap().contains("you took over"));
        assert!(send_it.load().unwrap().is_some());
    }

    #[test]
    fn a_hold_waits_until_the_inbox_has_an_item() {
        let control = RunControl::default();
        let checks = RefCell::new(vec![HoldCheck::Item(InboxId::FIRST), HoldCheck::Wait]);
        let pauses = Cell::new(0);
        let held = wait_held(
            &control,
            || Ok(checks.borrow_mut().pop().unwrap()),
            || pauses.set(pauses.get() + 1),
        )
        .unwrap();
        assert_eq!(held, Held::Item(InboxId::FIRST));
        assert_eq!(pauses.get(), 1);
    }

    #[test]
    fn off_from_another_connection_ends_the_run_with_the_off_stop() {
        let dir = tempfile::tempdir().unwrap();
        let send_it = proposed(dir.path());
        let active = running(&send_it);
        let control = RunControl::default();
        assert!(off_stop(
            &send_it,
            &monitor(dir.path()),
            &control,
            &active,
            Show::Later(80)
        )
        .is_none());
        control.stop();
        assert!(control.cancel.is_cancelled());
        let driven = off_stop(
            &send_it,
            &monitor(dir.path()),
            &control,
            &active,
            Show::Later(80),
        )
        .unwrap();
        assert!(driven.block.unwrap().contains("send-it off"));
        assert!(send_it.load().unwrap().is_none());
    }
}
