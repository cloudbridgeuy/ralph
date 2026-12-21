use crate::chat_process::SessionKey;
use crate::chat_thread::{AutoMode, ThreadId, ThreadRef};
use crate::chat_thread_cmd::ThreadOp;
use crate::serve_close::{CloseId, Closes, Consent, Offer, SessionRefusal};
use crate::serve_drain::DrainActivity;

use std::collections::BTreeSet;

pub const SHUTTING_DOWN: &str = "ralph serve is shutting down";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Running,
    Draining,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseMark {
    Clear,
    Set(ThreadRef),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Hello {
        proto: u32,
    },
    Stop,
    Send(SessionKey),
    Cancel(SessionKey),
    TurnDone(SessionKey),
    Thread(ThreadOp<ThreadId>),
    Open(SessionKey),
    Attach(SessionKey, CloseMark),
    Closed(SessionKey),
    CloseThread(ThreadId),
    CloseFailed(ThreadId),
    CloseMarked {
        name: ThreadId,
        auto: AutoMode,
    },
    Consent {
        name: ThreadId,
        id: CloseId,
        consent: Consent,
    },
    Settled(ThreadId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Open(SessionKey),
    Answer { proto: u32 },
    Refuse(String),
    RefuseSession(SessionKey, SessionRefusal),
    Run(SessionKey),
    RunThread(ThreadOp<ThreadId>),
    Cancel(SessionKey),
    Close(SessionKey),
    Exit,
    GateClose(ThreadId),
    Offer(Offer),
    Settle(Offer, Consent),
}

fn refused(key: SessionKey, refusal: SessionRefusal) -> Vec<Effect> {
    vec![Effect::RefuseSession(key, refusal)]
}

pub struct Supervisor {
    phase: Phase,
    open: Vec<SessionKey>,
    busy: Vec<SessionKey>,
    closing: Vec<SessionKey>,
    closes: Closes,
}

impl Supervisor {
    pub fn start() -> (Self, Vec<Effect>) {
        (
            Self {
                phase: Phase::Running,
                open: vec![SessionKey::Main],
                busy: Vec::new(),
                closing: Vec::new(),
                closes: Closes::default(),
            },
            vec![Effect::Open(SessionKey::Main)],
        )
    }

    pub fn settling(&self) -> bool {
        self.closes.in_flight()
    }

    pub fn drain_activity(&self) -> DrainActivity {
        if self.settling() {
            DrainActivity::Settling
        } else if !self.closing.is_empty() {
            DrainActivity::Teardown
        } else if !self.busy.is_empty() {
            DrainActivity::WaitingCancel
        } else {
            DrainActivity::Idle
        }
    }

    fn emit_close(&mut self, key: SessionKey) -> Option<Effect> {
        if self.closing.contains(&key) {
            return None;
        }
        self.closing.push(key.clone());
        Some(Effect::Close(key))
    }

    pub fn busy_threads(&self) -> BTreeSet<ThreadId> {
        self.busy
            .iter()
            .filter_map(|key| match key {
                SessionKey::Thread(id) => Some(id.clone()),
                SessionKey::Main => None,
            })
            .collect()
    }

    fn drain(&mut self) -> Vec<Effect> {
        if self.phase != Phase::Draining || self.settling() {
            return Vec::new();
        }
        if self.open.is_empty() {
            self.phase = Phase::Done;
            return vec![Effect::Exit];
        }
        let keys: Vec<SessionKey> = self
            .open
            .iter()
            .filter(|key| !self.busy.contains(key) && !self.closing.contains(key))
            .cloned()
            .collect();
        keys.into_iter()
            .filter_map(|key| self.emit_close(key))
            .collect()
    }

    pub fn step(&mut self, input: Input) -> Vec<Effect> {
        match (self.phase, input) {
            (Phase::Running, Input::Hello { proto }) => vec![Effect::Answer { proto }],
            (Phase::Running, Input::Send(SessionKey::Thread(name)))
                if self.closes.closing(&name) =>
            {
                refused(SessionKey::Thread(name), SessionRefusal::Closing)
            }
            (Phase::Running, Input::Send(key)) if self.closing.contains(&key) => {
                refused(key, SessionRefusal::Closing)
            }
            (Phase::Running, Input::Send(key)) if self.busy.contains(&key) => {
                refused(key, SessionRefusal::Busy)
            }
            (Phase::Running, Input::Send(key)) if self.open.contains(&key) => {
                self.busy.push(key.clone());
                vec![Effect::Run(key)]
            }
            (Phase::Running, Input::Send(key)) => refused(key, SessionRefusal::NotOpen),
            (_, Input::Send(_)) => vec![Effect::Refuse(SHUTTING_DOWN.to_string())],
            (Phase::Running, Input::Cancel(key)) if self.closing.contains(&key) => {
                refused(key, SessionRefusal::Closing)
            }
            (Phase::Running, Input::Cancel(key)) if self.busy.contains(&key) => {
                vec![Effect::Cancel(key)]
            }
            (Phase::Running, Input::Cancel(key)) if self.open.contains(&key) => {
                refused(key, SessionRefusal::NotRunning)
            }
            (Phase::Running, Input::Cancel(key)) => refused(key, SessionRefusal::NotOpen),
            (_, Input::Cancel(_)) => {
                vec![Effect::Refuse(SHUTTING_DOWN.to_string())]
            }
            (Phase::Running, Input::Open(SessionKey::Thread(name)))
                if self.closes.withdraw(&name).is_err() =>
            {
                refused(SessionKey::Thread(name), SessionRefusal::Closing)
            }
            (Phase::Running, Input::Open(key)) if self.closing.contains(&key) => {
                refused(key, SessionRefusal::Closing)
            }
            (Phase::Running, Input::Open(key)) if self.open.contains(&key) => {
                refused(key, SessionRefusal::AlreadyOpen)
            }
            (Phase::Running, Input::Open(key)) => {
                self.open.push(key.clone());
                vec![Effect::Open(key)]
            }
            (_, Input::Open(_)) => vec![Effect::Refuse(SHUTTING_DOWN.to_string())],
            (Phase::Running, Input::Attach(key, _)) if self.closing.contains(&key) => {
                refused(key, SessionRefusal::Closing)
            }
            (Phase::Running, Input::Attach(key, _))
                if key == SessionKey::Main || self.open.contains(&key) =>
            {
                Vec::new()
            }
            (Phase::Running, Input::Attach(SessionKey::Thread(name), _))
                if self.closes.closing(&name) =>
            {
                refused(SessionKey::Thread(name), SessionRefusal::Closing)
            }
            (Phase::Running, Input::Attach(_, CloseMark::Set(name))) => {
                vec![Effect::Refuse(format!(
                    "thread {name} is closed, /thread open {name} reopens it"
                ))]
            }
            (Phase::Running, Input::Attach(key, CloseMark::Clear)) => {
                self.open.push(key.clone());
                vec![Effect::Open(key)]
            }
            (_, Input::Attach(..)) => vec![Effect::Refuse(SHUTTING_DOWN.to_string())],
            (Phase::Running, Input::Thread(op))
                if named(&op).is_some_and(|name| self.closes.withdraw(name).is_err()) =>
            {
                named(&op)
                    .map(|name| refused(SessionKey::Thread(name.clone()), SessionRefusal::Closing))
                    .unwrap_or_default()
            }
            (Phase::Running, Input::Thread(op)) => match claimed_by(&op) {
                Some(key) if self.closing.contains(&key) => refused(key, SessionRefusal::Closing),
                Some(key) if self.busy.contains(&key) => refused(key, SessionRefusal::Busy),
                Some(key) if self.open.contains(&key) => self
                    .emit_close(key)
                    .into_iter()
                    .chain(std::iter::once(Effect::RunThread(op)))
                    .collect(),
                _ => vec![Effect::RunThread(op)],
            },
            (_, Input::Thread(_)) => {
                vec![Effect::Refuse(SHUTTING_DOWN.to_string())]
            }
            (_, Input::Hello { .. }) => {
                vec![Effect::Refuse(SHUTTING_DOWN.to_string())]
            }
            (Phase::Running, Input::Stop) if self.open.is_empty() && !self.settling() => {
                self.phase = Phase::Done;
                vec![Effect::Exit]
            }
            (Phase::Running, Input::Stop) => {
                self.phase = Phase::Draining;
                let keys: Vec<(SessionKey, bool)> = self
                    .open
                    .iter()
                    .map(|key| (key.clone(), self.busy.contains(key)))
                    .collect();
                let settling = self.settling();
                keys.into_iter()
                    .filter_map(|(key, busy)| match (busy, settling) {
                        (true, _) => Some(Effect::Cancel(key)),
                        (false, false) => self.emit_close(key),
                        (false, true) => None,
                    })
                    .collect()
            }
            (_, Input::Stop) => Vec::new(),
            (phase, Input::TurnDone(key)) => {
                self.busy.retain(|busy| *busy != key);
                match phase == Phase::Draining && self.open.contains(&key) && !self.settling() {
                    true => self.emit_close(key).into_iter().collect(),
                    false => Vec::new(),
                }
            }
            (Phase::Running, Input::CloseThread(name)) => {
                let key = SessionKey::Thread(name.clone());
                if self.closing.contains(&key) {
                    return refused(key, SessionRefusal::Closing);
                }
                if !self.open.contains(&key) {
                    return refused(key, SessionRefusal::NotOpen);
                }
                if self.busy.contains(&key) {
                    return refused(key, SessionRefusal::Busy);
                }
                match self.closes.reserve(&name) {
                    Ok(()) => vec![Effect::GateClose(name)],
                    Err(refusal) => refused(key, refusal),
                }
            }
            (_, Input::CloseThread(_)) => {
                vec![Effect::Refuse(SHUTTING_DOWN.to_string())]
            }
            (_, Input::CloseFailed(name) | Input::Settled(name)) => {
                self.closes.release(&name);
                self.drain()
            }
            (_, Input::CloseMarked { name, auto }) => {
                let key = SessionKey::Thread(name.clone());
                self.open.retain(|open| *open != key);
                self.closing.retain(|closing| *closing != key);
                let mut effects = match self.closes.offer(name, auto) {
                    Some(offer) => vec![Effect::Offer(offer)],
                    None => Vec::new(),
                };
                effects.extend(self.drain());
                effects
            }
            (Phase::Running, Input::Consent { name, id, consent }) => {
                match self.closes.consent(&name, id) {
                    Ok(offer) => vec![Effect::Settle(offer, consent)],
                    Err(refusal) => refused(SessionKey::Thread(name), refusal),
                }
            }
            (_, Input::Consent { .. }) => {
                vec![Effect::Refuse(SHUTTING_DOWN.to_string())]
            }
            (phase, Input::Closed(key)) => {
                let before = self.open.len();
                self.open.retain(|open| *open != key);
                self.busy.retain(|busy| *busy != key);
                self.closing.retain(|closing| *closing != key);
                if phase == Phase::Draining
                    && before != self.open.len()
                    && self.open.is_empty()
                    && !self.settling()
                {
                    self.phase = Phase::Done;
                    vec![Effect::Exit]
                } else {
                    Vec::new()
                }
            }
        }
    }
}

fn named(op: &ThreadOp<ThreadId>) -> Option<&ThreadId> {
    match op {
        ThreadOp::Open(opts) => Some(&opts.name),
        ThreadOp::Pull(name)
        | ThreadOp::Park(name)
        | ThreadOp::Revive(name)
        | ThreadOp::Drop(name)
        | ThreadOp::Merge { name, .. } => Some(name),
        ThreadOp::Ls { .. } => None,
    }
}

fn claimed_by(op: &ThreadOp<ThreadId>) -> Option<SessionKey> {
    match op {
        ThreadOp::Pull(name)
        | ThreadOp::Park(name)
        | ThreadOp::Drop(name)
        | ThreadOp::Merge { name, .. } => Some(SessionKey::Thread(name.clone())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_thread::ThreadId;

    #[test]
    fn start_opens_main() {
        let (_, effects) = Supervisor::start();
        assert_eq!(effects, vec![Effect::Open(SessionKey::Main)]);
    }

    #[test]
    fn exit_only_after_main_closed() {
        let (mut sup, _) = Supervisor::start();
        assert_eq!(sup.step(Input::Stop), vec![Effect::Close(SessionKey::Main)]);
        assert_eq!(
            sup.step(Input::Closed(SessionKey::Main)),
            vec![Effect::Exit]
        );
    }

    #[test]
    fn second_stop_is_a_no_op() {
        let (mut sup, _) = Supervisor::start();
        sup.step(Input::Stop);
        assert_eq!(sup.step(Input::Stop), Vec::new());
    }

    #[test]
    fn hello_answered_then_refused_while_draining() {
        let (mut sup, _) = Supervisor::start();
        assert_eq!(
            sup.step(Input::Hello { proto: 1 }),
            vec![Effect::Answer { proto: 1 }]
        );
        sup.step(Input::Stop);
        assert_eq!(
            sup.step(Input::Hello { proto: 1 }),
            vec![Effect::Refuse(SHUTTING_DOWN.to_string())]
        );
    }

    #[test]
    fn send_to_open_main_runs_a_turn() {
        let (mut sup, _) = Supervisor::start();
        assert_eq!(
            sup.step(Input::Send(SessionKey::Main)),
            vec![Effect::Run(SessionKey::Main)]
        );
    }

    #[test]
    fn send_to_a_closed_thread_is_refused() {
        let (mut sup, _) = Supervisor::start();
        let key = SessionKey::Thread(ThreadId::parse("side").unwrap());
        assert_eq!(
            sup.step(Input::Send(key)),
            refused(SessionKey::Thread(side()), SessionRefusal::NotOpen)
        );
    }

    #[test]
    fn send_while_draining_is_refused() {
        let (mut sup, _) = Supervisor::start();
        sup.step(Input::Stop);
        assert_eq!(
            sup.step(Input::Send(SessionKey::Main)),
            vec![Effect::Refuse(SHUTTING_DOWN.to_string())]
        );
    }

    #[test]
    fn send_to_busy_session_is_refused() {
        let (mut sup, _) = Supervisor::start();
        sup.step(Input::Send(SessionKey::Main));
        assert_eq!(
            sup.step(Input::Send(SessionKey::Main)),
            refused(SessionKey::Main, SessionRefusal::Busy)
        );
    }

    #[test]
    fn turn_done_frees_the_session() {
        let (mut sup, _) = Supervisor::start();
        sup.step(Input::Send(SessionKey::Main));
        sup.step(Input::TurnDone(SessionKey::Main));
        assert_eq!(
            sup.step(Input::Send(SessionKey::Main)),
            vec![Effect::Run(SessionKey::Main)]
        );
    }

    fn side() -> ThreadId {
        ThreadId::parse("side").unwrap()
    }

    #[test]
    fn merge_of_busy_thread_is_refused() {
        let (mut sup, _) = Supervisor::start();
        sup.open.push(SessionKey::Thread(side()));
        sup.step(Input::Send(SessionKey::Thread(side())));
        for op in [
            ThreadOp::Merge {
                name: side(),
                view: false,
            },
            ThreadOp::Park(side()),
            ThreadOp::Drop(side()),
        ] {
            assert_eq!(
                sup.step(Input::Thread(op)),
                refused(SessionKey::Thread(side()), SessionRefusal::Busy)
            );
        }
        let revive = ThreadOp::Revive(side());
        assert_eq!(
            sup.step(Input::Thread(revive.clone())),
            vec![Effect::RunThread(revive)]
        );
    }

    #[test]
    fn duplicate_open_is_refused() {
        let (mut sup, _) = Supervisor::start();
        let key = SessionKey::Thread(side());
        assert_eq!(
            sup.step(Input::Open(key.clone())),
            vec![Effect::Open(key.clone())]
        );
        assert_eq!(
            sup.step(Input::Open(key)),
            refused(SessionKey::Thread(side()), SessionRefusal::AlreadyOpen)
        );
    }

    #[test]
    fn drop_closes_the_thread_session() {
        let (mut sup, _) = Supervisor::start();
        let key = SessionKey::Thread(side());
        sup.step(Input::Open(key.clone()));
        let drop = ThreadOp::Drop(side());
        assert_eq!(
            sup.step(Input::Thread(drop.clone())),
            vec![Effect::Close(key), Effect::RunThread(drop)]
        );
        let elsewhere = ThreadOp::Drop(ThreadId::parse("other").unwrap());
        assert_eq!(
            sup.step(Input::Thread(elsewhere.clone())),
            vec![Effect::RunThread(elsewhere)]
        );
    }

    #[test]
    fn open_with_auto_reaches_the_shell() {
        use crate::chat_thread::AutoMode;
        use crate::chat_thread_cmd::OpenOpts;
        let (mut sup, _) = Supervisor::start();
        let open = |auto| {
            ThreadOp::Open(OpenOpts {
                name: side(),
                new: false,
                auto,
                model: None,
            })
        };
        for auto in [Some(AutoMode::Merge), Some(AutoMode::Drop), None] {
            assert_eq!(
                sup.step(Input::Thread(open(auto))),
                vec![Effect::RunThread(open(auto))]
            );
        }
    }

    #[test]
    fn stop_cancels_a_busy_turn_and_closes_after_it_ends() {
        let (mut sup, _) = Supervisor::start();
        sup.step(Input::Send(SessionKey::Main));
        assert_eq!(
            sup.step(Input::Stop),
            vec![Effect::Cancel(SessionKey::Main)]
        );
        assert_eq!(
            sup.step(Input::TurnDone(SessionKey::Main)),
            vec![Effect::Close(SessionKey::Main)]
        );
        assert_eq!(
            sup.step(Input::Closed(SessionKey::Main)),
            vec![Effect::Exit]
        );
    }

    #[test]
    fn a_turn_ending_while_running_closes_nothing() {
        let (mut sup, _) = Supervisor::start();
        sup.step(Input::Send(SessionKey::Main));
        assert_eq!(sup.step(Input::TurnDone(SessionKey::Main)), Vec::new());
    }

    #[test]
    fn draining_refuses_thread_ops() {
        let (mut sup, _) = Supervisor::start();
        sup.step(Input::Stop);
        assert_eq!(
            sup.step(Input::Thread(ThreadOp::Pull(side()))),
            vec![Effect::Refuse(SHUTTING_DOWN.to_string())]
        );
    }

    #[test]
    fn cancel_of_a_busy_session_cancels_it() {
        let (mut sup, _) = Supervisor::start();
        sup.step(Input::Send(SessionKey::Main));
        assert_eq!(
            sup.step(Input::Cancel(SessionKey::Main)),
            vec![Effect::Cancel(SessionKey::Main)]
        );
    }

    #[test]
    fn cancel_of_an_idle_or_closed_session_is_refused() {
        let (mut sup, _) = Supervisor::start();
        assert_eq!(
            sup.step(Input::Cancel(SessionKey::Main)),
            refused(SessionKey::Main, SessionRefusal::NotRunning)
        );
        assert_eq!(
            sup.step(Input::Cancel(SessionKey::Thread(side()))),
            refused(SessionKey::Thread(side()), SessionRefusal::NotOpen)
        );
    }

    #[test]
    fn cancel_while_draining_is_refused() {
        let (mut sup, _) = Supervisor::start();
        sup.step(Input::Send(SessionKey::Main));
        sup.step(Input::Stop);
        assert_eq!(
            sup.step(Input::Cancel(SessionKey::Main)),
            vec![Effect::Refuse(SHUTTING_DOWN.to_string())]
        );
    }

    #[test]
    fn closed_unknown_key_is_ignored() {
        let (mut sup, _) = Supervisor::start();
        sup.step(Input::Closed(SessionKey::Main));
        assert_eq!(sup.step(Input::Closed(SessionKey::Main)), Vec::new());
    }

    fn closing_refusal() -> Vec<Effect> {
        refused(SessionKey::Thread(side()), SessionRefusal::Closing)
    }

    fn offered(sup: &mut Supervisor) -> Offer {
        sup.step(Input::Open(SessionKey::Thread(side())));
        sup.step(Input::CloseThread(side()));
        let effects = sup.step(Input::CloseMarked {
            name: side(),
            auto: AutoMode::Merge,
        });
        match effects.as_slice() {
            [Effect::Offer(offer)] => offer.clone(),
            other => panic!("expected an offer, got {other:?}"),
        }
    }

    fn consent(offer: &Offer, consent: Consent) -> Input {
        Input::Consent {
            name: offer.name.clone(),
            id: offer.id,
            consent,
        }
    }

    #[test]
    fn a_close_reserves_the_thread_against_send_and_open() {
        let (mut sup, _) = Supervisor::start();
        let key = SessionKey::Thread(side());
        sup.step(Input::Open(key.clone()));
        assert_eq!(
            sup.step(Input::CloseThread(side())),
            vec![Effect::GateClose(side())]
        );
        assert_eq!(sup.step(Input::Send(key.clone())), closing_refusal());
        assert_eq!(sup.step(Input::Open(key)), closing_refusal());
        assert_eq!(sup.step(Input::CloseThread(side())), closing_refusal());
        assert_eq!(
            sup.step(Input::Thread(ThreadOp::Drop(side()))),
            closing_refusal()
        );
    }

    #[test]
    fn a_consent_settles_only_once() {
        let (mut sup, _) = Supervisor::start();
        let offer = offered(&mut sup);
        assert_eq!(
            sup.step(consent(&offer, Consent::Yes)),
            vec![Effect::Settle(offer.clone(), Consent::Yes)]
        );
        assert!(matches!(
            sup.step(consent(&offer, Consent::Yes)).as_slice(),
            [Effect::RefuseSession(..)]
        ));
        assert_eq!(
            sup.step(Input::Send(SessionKey::Thread(side()))),
            closing_refusal()
        );
        sup.step(Input::Settled(side()));
        assert!(matches!(
            sup.step(consent(&offer, Consent::Yes)).as_slice(),
            [Effect::RefuseSession(..)]
        ));
    }

    #[test]
    fn a_stale_close_id_is_refused() {
        let (mut sup, _) = Supervisor::start();
        let stale = offered(&mut sup);
        sup.step(Input::Open(SessionKey::Thread(side())));
        let fresh = offered(&mut sup);
        assert_ne!(stale.id, fresh.id);
        assert!(matches!(
            sup.step(consent(&stale, Consent::Yes)).as_slice(),
            [Effect::RefuseSession(..)]
        ));
        assert_eq!(
            sup.step(consent(&fresh, Consent::No)),
            vec![Effect::Settle(fresh, Consent::No)]
        );
    }

    #[test]
    fn reopening_a_thread_withdraws_its_offer() {
        let (mut sup, _) = Supervisor::start();
        let offer = offered(&mut sup);
        let key = SessionKey::Thread(side());
        assert_eq!(sup.step(Input::Open(key.clone())), vec![Effect::Open(key)]);
        assert!(matches!(
            sup.step(consent(&offer, Consent::Yes)).as_slice(),
            [Effect::RefuseSession(..)]
        ));
    }

    #[test]
    fn a_named_drop_wins_over_an_offered_close() {
        let (mut sup, _) = Supervisor::start();
        let offer = offered(&mut sup);
        let drop = ThreadOp::Drop(side());
        assert_eq!(
            sup.step(Input::Thread(drop.clone())),
            vec![Effect::RunThread(drop)]
        );
        assert!(matches!(
            sup.step(consent(&offer, Consent::Yes)).as_slice(),
            [Effect::RefuseSession(..)]
        ));
    }

    #[test]
    fn a_busy_thread_cannot_be_closed() {
        let (mut sup, _) = Supervisor::start();
        assert_eq!(
            sup.step(Input::CloseThread(side())),
            refused(SessionKey::Thread(side()), SessionRefusal::NotOpen)
        );
        let key = SessionKey::Thread(side());
        sup.step(Input::Open(key.clone()));
        sup.step(Input::Send(key));
        assert_eq!(
            sup.step(Input::CloseThread(side())),
            refused(SessionKey::Thread(side()), SessionRefusal::Busy)
        );
    }

    fn settling_main(sup: &mut Supervisor) -> Offer {
        let offer = offered(sup);
        sup.step(consent(&offer, Consent::Yes));
        offer
    }

    #[test]
    fn attach_reopens_an_open_thread_that_is_not_live() {
        let (mut sup, _) = Supervisor::start();
        let key = SessionKey::Thread(side());
        assert_eq!(
            sup.step(Input::Attach(key.clone(), CloseMark::Clear)),
            vec![Effect::Open(key)]
        );
    }

    #[test]
    fn a_reopened_thread_then_sends() {
        let (mut sup, _) = Supervisor::start();
        let key = SessionKey::Thread(side());
        sup.step(Input::Attach(key.clone(), CloseMark::Clear));
        assert_eq!(sup.step(Input::Send(key.clone())), vec![Effect::Run(key)]);
    }

    #[test]
    fn attach_to_a_live_thread_opens_nothing() {
        let (mut sup, _) = Supervisor::start();
        let key = SessionKey::Thread(side());
        sup.step(Input::Open(key.clone()));
        assert_eq!(sup.step(Input::Attach(key, CloseMark::Clear)), Vec::new());
    }

    #[test]
    fn attach_to_main_opens_nothing() {
        let (mut sup, _) = Supervisor::start();
        assert_eq!(
            sup.step(Input::Attach(SessionKey::Main, CloseMark::Clear)),
            Vec::new()
        );
    }

    #[test]
    fn attach_to_a_closing_thread_is_refused() {
        let (mut sup, _) = Supervisor::start();
        offered(&mut sup);
        let key = SessionKey::Thread(side());
        assert_eq!(
            sup.step(Input::Attach(key.clone(), CloseMark::Clear)),
            refused(key, SessionRefusal::Closing)
        );
    }

    #[test]
    fn attach_while_draining_is_refused() {
        let (mut sup, _) = Supervisor::start();
        sup.step(Input::Stop);
        assert_eq!(
            sup.step(Input::Attach(SessionKey::Thread(side()), CloseMark::Clear)),
            vec![Effect::Refuse(SHUTTING_DOWN.to_string())]
        );
    }

    fn closed_mark() -> CloseMark {
        CloseMark::Set(ThreadRef::parse("auth work").unwrap())
    }

    #[test]
    fn attach_to_a_closed_thread_that_is_not_live_is_refused() {
        let (mut sup, _) = Supervisor::start();
        let key = SessionKey::Thread(side());
        assert_eq!(
            sup.step(Input::Attach(key, closed_mark())),
            vec![Effect::Refuse(
                "thread auth work is closed, /thread open auth work reopens it".to_string()
            )]
        );
    }

    #[test]
    fn open_still_reopens_a_closed_thread_after_a_refused_attach() {
        let (mut sup, _) = Supervisor::start();
        let key = SessionKey::Thread(side());
        sup.step(Input::Attach(key.clone(), closed_mark()));
        assert_eq!(sup.step(Input::Open(key.clone())), vec![Effect::Open(key)]);
    }

    #[test]
    fn attach_to_a_live_thread_ignores_the_closed_mark() {
        let (mut sup, _) = Supervisor::start();
        let key = SessionKey::Thread(side());
        sup.step(Input::Open(key.clone()));
        assert_eq!(sup.step(Input::Attach(key, closed_mark())), Vec::new());
    }

    #[test]
    fn stop_keeps_main_open_while_a_thread_settles() {
        let (mut sup, _) = Supervisor::start();
        settling_main(&mut sup);
        assert!(sup.settling());
        assert_eq!(sup.step(Input::Stop), Vec::new());
        assert_eq!(sup.step(Input::Stop), Vec::new());
    }

    #[test]
    fn main_closes_after_the_settlement_ends() {
        let (mut sup, _) = Supervisor::start();
        settling_main(&mut sup);
        sup.step(Input::Stop);
        assert_eq!(
            sup.step(Input::Settled(side())),
            vec![Effect::Close(SessionKey::Main)]
        );
        assert!(!sup.settling());
        assert_eq!(
            sup.step(Input::Closed(SessionKey::Main)),
            vec![Effect::Exit]
        );
    }

    #[test]
    fn supervisor_busy_threads_tracks_send_and_turn_done() {
        let (mut sup, _) = Supervisor::start();
        let key = SessionKey::Thread(side());
        sup.step(Input::Open(key.clone()));
        assert!(sup.busy_threads().is_empty());
        sup.step(Input::Send(SessionKey::Main));
        assert!(sup.busy_threads().is_empty());
        sup.step(Input::Send(key.clone()));
        assert_eq!(
            sup.busy_threads(),
            std::collections::BTreeSet::from([side()])
        );
        sup.step(Input::TurnDone(key));
        assert!(sup.busy_threads().is_empty());
    }
}
