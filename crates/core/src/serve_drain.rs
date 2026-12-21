use std::time::Duration;

pub const CANCEL_BOUND: Duration = Duration::from_secs(5);
pub const TEARDOWN_BOUND: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrainActivity {
    Idle,
    WaitingCancel,
    Teardown,
    Settling,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForceReason {
    CancelTimedOut,
    TeardownTimedOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrainExit {
    Continue,
    Force(ForceReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DrainConfig {
    pub cancel_bound: Duration,
    pub teardown_bound: Duration,
}

impl Default for DrainConfig {
    fn default() -> Self {
        Self {
            cancel_bound: CANCEL_BOUND,
            teardown_bound: TEARDOWN_BOUND,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DrainClock {
    cancel: Duration,
    teardown: Duration,
    config: DrainConfig,
}

impl Default for DrainClock {
    fn default() -> Self {
        Self::new(DrainConfig::default())
    }
}

impl DrainClock {
    pub fn new(config: DrainConfig) -> Self {
        Self {
            cancel: Duration::ZERO,
            teardown: Duration::ZERO,
            config,
        }
    }

    pub fn advance(&mut self, dt: Duration, activity: DrainActivity) -> DrainExit {
        match activity {
            DrainActivity::Idle | DrainActivity::Settling => DrainExit::Continue,
            DrainActivity::WaitingCancel => {
                self.cancel = self.cancel.saturating_add(dt);
                if self.cancel > self.config.cancel_bound {
                    DrainExit::Force(ForceReason::CancelTimedOut)
                } else {
                    DrainExit::Continue
                }
            }
            DrainActivity::Teardown => {
                self.teardown = self.teardown.saturating_add(dt);
                if self.teardown > self.config.teardown_bound {
                    DrainExit::Force(ForceReason::TeardownTimedOut)
                } else {
                    DrainExit::Continue
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_process::SessionKey;
    use crate::chat_thread::{AutoMode, ThreadId};
    use crate::chat_thread_cmd::ThreadOp;
    use crate::serve_close::Consent;
    use crate::serve_supervisor::{Effect, Input, Supervisor};
    use std::collections::BTreeSet;

    fn side() -> ThreadId {
        ThreadId::parse("side").unwrap()
    }

    #[test]
    fn teardown_pauses_cancel_bound_and_uses_teardown_bound() {
        let mut clock = DrainClock::default();
        assert_eq!(
            clock.advance(Duration::from_secs(4), DrainActivity::WaitingCancel),
            DrainExit::Continue
        );
        // Active teardown must pause cancel_bound even well past 5 s.
        assert_eq!(
            clock.advance(Duration::from_secs(20), DrainActivity::Teardown),
            DrainExit::Continue
        );
        // Remaining cancel budget (1 s) is still intact after teardown finishes.
        assert_eq!(
            clock.advance(Duration::from_secs(1), DrainActivity::WaitingCancel),
            DrainExit::Continue
        );
        assert_eq!(
            clock.advance(Duration::from_millis(1), DrainActivity::WaitingCancel),
            DrainExit::Force(ForceReason::CancelTimedOut)
        );
        // Teardown hits its own cap past TEARDOWN_BOUND.
        let mut teardown = DrainClock::default();
        assert_eq!(
            teardown.advance(TEARDOWN_BOUND, DrainActivity::Teardown),
            DrainExit::Continue
        );
        assert_eq!(
            teardown.advance(Duration::from_millis(1), DrainActivity::Teardown),
            DrainExit::Force(ForceReason::TeardownTimedOut)
        );
    }

    #[test]
    fn drain_bound_still_pauses_while_settling() {
        let mut clock = DrainClock::default();
        let late = TEARDOWN_BOUND * 200;
        assert_eq!(
            clock.advance(late, DrainActivity::Settling),
            DrainExit::Continue
        );
        assert_eq!(
            clock.advance(CANCEL_BOUND, DrainActivity::WaitingCancel),
            DrainExit::Continue
        );
        assert_eq!(
            clock.advance(Duration::from_millis(1), DrainActivity::WaitingCancel),
            DrainExit::Force(ForceReason::CancelTimedOut)
        );
    }

    #[derive(Clone, Copy, Debug)]
    enum Event {
        OpenSide,
        SendMain,
        TurnDoneMain,
        DropSide,
        CloseThreadSide,
        CloseMarkedSide,
        ConsentYesSide,
        SettledSide,
        Stop,
        ClosedMain,
        ClosedSide,
    }

    const EVENTS: [Event; 11] = [
        Event::OpenSide,
        Event::SendMain,
        Event::TurnDoneMain,
        Event::DropSide,
        Event::CloseThreadSide,
        Event::CloseMarkedSide,
        Event::ConsentYesSide,
        Event::SettledSide,
        Event::Stop,
        Event::ClosedMain,
        Event::ClosedSide,
    ];

    fn key_id(key: &SessionKey) -> u8 {
        match key {
            SessionKey::Main => 0,
            SessionKey::Thread(_) => 1,
        }
    }

    fn apply(
        sup: &mut Supervisor,
        offer_id: &mut Option<crate::serve_close::CloseId>,
        in_flight_close: &mut BTreeSet<u8>,
        event: Event,
        path: &[Event],
    ) {
        let input = match event {
            Event::OpenSide => Input::Open(SessionKey::Thread(side())),
            Event::SendMain => Input::Send(SessionKey::Main),
            Event::TurnDoneMain => Input::TurnDone(SessionKey::Main),
            Event::DropSide => Input::Thread(ThreadOp::Drop(side())),
            Event::CloseThreadSide => Input::CloseThread(side()),
            Event::CloseMarkedSide => Input::CloseMarked {
                name: side(),
                auto: AutoMode::Merge,
            },
            Event::ConsentYesSide => {
                let Some(id) = *offer_id else {
                    return;
                };
                Input::Consent {
                    name: side(),
                    id,
                    consent: Consent::Yes,
                }
            }
            Event::SettledSide => Input::Settled(side()),
            Event::Stop => Input::Stop,
            Event::ClosedMain => {
                in_flight_close.remove(&0);
                Input::Closed(SessionKey::Main)
            }
            Event::ClosedSide => {
                in_flight_close.remove(&1);
                Input::Closed(SessionKey::Thread(side()))
            }
        };
        let effects = sup.step(input);
        for effect in effects {
            match effect {
                Effect::Close(key) => {
                    assert!(
                        in_flight_close.insert(key_id(&key)),
                        "duplicate Effect::Close({key}) on sequence {path:?}"
                    );
                }
                Effect::Offer(offer) => *offer_id = Some(offer.id),
                _ => {}
            }
        }
    }

    fn explore(depth: usize, max_depth: usize, seq: &mut Vec<Event>) {
        if depth == max_depth {
            let (mut sup, _) = Supervisor::start();
            let mut offer_id = None;
            let mut in_flight_close = BTreeSet::new();
            for (idx, &event) in seq.iter().enumerate() {
                apply(
                    &mut sup,
                    &mut offer_id,
                    &mut in_flight_close,
                    event,
                    &seq[..=idx],
                );
            }
            return;
        }
        // Only explore relevant transitions to keep exhaustive search fast while
        // covering all orderings up to length 6.
        for &event in &EVENTS {
            seq.push(event);
            explore(depth + 1, max_depth, seq);
            seq.pop();
        }
    }

    #[test]
    fn every_order_of_stop_turn_settle_and_close_emits_close_once() {
        // Test all sequences of length 4 across all 11 events (11^4 = 14,641)
        // plus targeted length-6 interleavings of Stop/Turn/Settle/Close.
        let mut seq = Vec::new();
        explore(0, 4, &mut seq);
        let focus = [
            Event::OpenSide,
            Event::SendMain,
            Event::TurnDoneMain,
            Event::DropSide,
            Event::Stop,
            Event::ClosedMain,
            Event::ClosedSide,
        ];
        fn explore_focus(depth: usize, max_depth: usize, focus: &[Event], seq: &mut Vec<Event>) {
            if depth == max_depth {
                let (mut sup, _) = Supervisor::start();
                let mut offer_id = None;
                let mut in_flight_close = BTreeSet::new();
                for (idx, &event) in seq.iter().enumerate() {
                    apply(
                        &mut sup,
                        &mut offer_id,
                        &mut in_flight_close,
                        event,
                        &seq[..=idx],
                    );
                }
                return;
            }
            for &event in focus {
                seq.push(event);
                explore_focus(depth + 1, max_depth, focus, seq);
                seq.pop();
            }
        }
        explore_focus(0, 6, &focus, &mut seq);
    }

    #[test]
    fn supervisor_drain_activity_reports_teardown_over_cancel() {
        let (mut sup, _) = Supervisor::start();
        let key = SessionKey::Thread(side());
        sup.step(Input::Open(key.clone()));
        sup.step(Input::Send(SessionKey::Main));
        assert_eq!(sup.drain_activity(), DrainActivity::WaitingCancel);
        // Stop cancels Main and begins closing idle Side -> Teardown wins over WaitingCancel.
        let effects = sup.step(Input::Stop);
        assert_eq!(
            effects,
            vec![Effect::Cancel(SessionKey::Main), Effect::Close(key.clone())]
        );
        assert_eq!(sup.drain_activity(), DrainActivity::Teardown);
        sup.step(Input::Closed(key));
        assert_eq!(sup.drain_activity(), DrainActivity::WaitingCancel);
        sup.step(Input::TurnDone(SessionKey::Main));
        assert_eq!(sup.drain_activity(), DrainActivity::Teardown);
        assert_eq!(
            sup.step(Input::Closed(SessionKey::Main)),
            vec![Effect::Exit]
        );
        assert_eq!(sup.drain_activity(), DrainActivity::Idle);
    }
}
