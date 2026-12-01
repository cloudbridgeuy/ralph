use super::ask::{ask_proposed, asks_after, Wire};
use super::open::OpenSession;
use crate::chat::send_it::{dispatch_at, tick, took_over_at, Active, Driven, Show};
use ralph_core::chat_hold::HoldFilter;
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_send_it::{Ended, Ticked, Trust};
use ralph_core::chat_status::Route;
use ralph_core::worker::Report;
use ralph_server::chat::port::SessionPort;
use ralph_server::chat::send_it::{Screen, SendIt};
use ralph_server::chat::serve_proto::ServerMsg;
use ralph_server::chat::session::{At, PeerUid, Reply};
use ralph_server::chat::turn::TurnOutcome;
use std::collections::HashSet;

const RUN_ENDED: &str = "The send-it run ended.";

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
        drained: &[],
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

pub(super) fn drive(host: &mut impl RunHost, first: Driven) -> Option<String> {
    let mut driven = first;
    loop {
        driven = match (driven.active.take(), driven.route.take()) {
            (Some(active), Some(Route::Send(line))) => host.turn(active, line),
            (Some(active), Some(Route::Hold(filter))) => host.hold(active, filter),
            _ => return driven.block,
        };
    }
}

struct Live<'a, 'w> {
    open: &'a OpenSession,
    wire: &'a mut Wire<'w>,
    show: Show,
}

impl RunHost for Live<'_, '_> {
    fn turn(&mut self, active: Active, line: String) -> Driven {
        let session = &self.open.session;
        let outcome = self.open.turn(&line);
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
        };
        let ticked = tick_after(&session.send_it, &active, &turned);
        dispatch_at(&session.send_it, ticked, &session.core, self.show)
    }

    fn hold(&mut self, active: Active, _filter: HoldFilter) -> Driven {
        took_over_at(&self.open.session.send_it, &active, self.show)
    }
}

pub(super) fn run(open: &OpenSession, started: Ticked, wire: &mut Wire, width: usize) -> String {
    let show = Show::Later(width);
    let first = dispatch_at(&open.session.send_it, started, &open.session.core, show);
    let mut live = Live { open, wire, show };
    drive(&mut live, first).unwrap_or_else(|| RUN_ENDED.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::sink::SocketSink;
    use ralph_core::chat_send_it::{Limits, Next, Seen, StopReason, VerifyMode};
    use ralph_core::turn_event::{TurnEvent, TurnSink};
    use ralph_server::chat::send_it::SendIt;
    use ralph_server::chat::session::PeerUid;
    use serde_json::json;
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
        let side = SessionKey::Thread(ralph_core::chat_thread::ThreadName::parse("side").unwrap());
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
        assert_eq!(drive(&mut host, first), Some("done".to_string()));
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
        assert_eq!(drive(&mut host, first), Some("held".to_string()));
        assert_eq!(host.turns, 0);
    }
}
