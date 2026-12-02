use crate::chat_process::SessionKey;
use crate::chat_thread::{AutoMode, ThreadId};
use crate::chat_thread_cmd::ThreadOp;
use crate::serve_close::{CloseId, Closes, Consent, Offer};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Running,
    Draining,
    Done,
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
    Run(SessionKey),
    RunThread(ThreadOp<ThreadId>),
    Cancel(SessionKey),
    Close(SessionKey),
    Exit,
    GateClose(ThreadId),
    Offer(Offer),
    Settle(Offer, Consent),
}

pub struct Supervisor {
    phase: Phase,
    open: Vec<SessionKey>,
    busy: Vec<SessionKey>,
    closes: Closes,
}

impl Supervisor {
    pub fn start() -> (Self, Vec<Effect>) {
        (
            Self {
                phase: Phase::Running,
                open: vec![SessionKey::Main],
                busy: Vec::new(),
                closes: Closes::default(),
            },
            vec![Effect::Open(SessionKey::Main)],
        )
    }

    pub fn settling(&self) -> bool {
        self.closes.in_flight()
    }

    fn drain(&mut self) -> Vec<Effect> {
        if self.phase != Phase::Draining || self.settling() {
            return Vec::new();
        }
        if self.open.is_empty() {
            self.phase = Phase::Done;
            return vec![Effect::Exit];
        }
        self.open
            .iter()
            .filter(|key| !self.busy.contains(key))
            .cloned()
            .map(Effect::Close)
            .collect()
    }

    pub fn step(&mut self, input: Input) -> Vec<Effect> {
        match (self.phase, input) {
            (Phase::Running, Input::Hello { proto }) => vec![Effect::Answer { proto }],
            (Phase::Running, Input::Send(SessionKey::Thread(name)))
                if self.closes.closing(&name) =>
            {
                vec![Effect::Refuse(format!("thread {name} is closing"))]
            }
            (Phase::Running, Input::Send(key)) if self.busy.contains(&key) => {
                vec![Effect::Refuse(format!("{key} is busy"))]
            }
            (Phase::Running, Input::Send(key)) if self.open.contains(&key) => {
                self.busy.push(key.clone());
                vec![Effect::Run(key)]
            }
            (Phase::Running, Input::Send(key)) => {
                vec![Effect::Refuse(format!("{key} is not open"))]
            }
            (_, Input::Send(_)) => vec![Effect::Refuse("ralph serve is shutting down".to_string())],
            (Phase::Running, Input::Cancel(key)) if self.busy.contains(&key) => {
                vec![Effect::Cancel(key)]
            }
            (Phase::Running, Input::Cancel(key)) if self.open.contains(&key) => {
                vec![Effect::Refuse(format!("{key} is not running a turn"))]
            }
            (Phase::Running, Input::Cancel(key)) => {
                vec![Effect::Refuse(format!("{key} is not open"))]
            }
            (_, Input::Cancel(_)) => {
                vec![Effect::Refuse("ralph serve is shutting down".to_string())]
            }
            (Phase::Running, Input::Open(SessionKey::Thread(name)))
                if self.closes.withdraw(&name).is_err() =>
            {
                vec![Effect::Refuse(format!("thread {name} is closing"))]
            }
            (Phase::Running, Input::Open(key)) if self.open.contains(&key) => {
                vec![Effect::Refuse(format!("{key} is already open"))]
            }
            (Phase::Running, Input::Open(key)) => {
                self.open.push(key.clone());
                vec![Effect::Open(key)]
            }
            (_, Input::Open(_)) => vec![Effect::Refuse("ralph serve is shutting down".to_string())],
            (Phase::Running, Input::Thread(ThreadOp::Open(opts))) if opts.auto.is_some() => {
                vec![Effect::Refuse(
                    "auto merge/drop is not supported by serve yet".to_string(),
                )]
            }
            (Phase::Running, Input::Thread(op))
                if named(&op).is_some_and(|name| self.closes.withdraw(name).is_err()) =>
            {
                let name = named(&op).map(ToString::to_string).unwrap_or_default();
                vec![Effect::Refuse(format!("thread {name} is closing"))]
            }
            (Phase::Running, Input::Thread(op)) => match claimed_by(&op) {
                Some(key) if self.busy.contains(&key) => {
                    vec![Effect::Refuse(format!("{key} is busy"))]
                }
                Some(key) if self.open.contains(&key) => {
                    vec![Effect::Close(key), Effect::RunThread(op)]
                }
                _ => vec![Effect::RunThread(op)],
            },
            (_, Input::Thread(_)) => {
                vec![Effect::Refuse("ralph serve is shutting down".to_string())]
            }
            (_, Input::Hello { .. }) => {
                vec![Effect::Refuse("ralph serve is shutting down".to_string())]
            }
            (Phase::Running, Input::Stop) if self.open.is_empty() && !self.settling() => {
                self.phase = Phase::Done;
                vec![Effect::Exit]
            }
            (Phase::Running, Input::Stop) => {
                self.phase = Phase::Draining;
                self.open
                    .iter()
                    .cloned()
                    .filter_map(|key| match (self.busy.contains(&key), self.settling()) {
                        (true, _) => Some(Effect::Cancel(key)),
                        (false, false) => Some(Effect::Close(key)),
                        (false, true) => None,
                    })
                    .collect()
            }
            (_, Input::Stop) => Vec::new(),
            (phase, Input::TurnDone(key)) => {
                self.busy.retain(|busy| *busy != key);
                match phase == Phase::Draining && self.open.contains(&key) && !self.settling() {
                    true => vec![Effect::Close(key)],
                    false => Vec::new(),
                }
            }
            (Phase::Running, Input::CloseThread(name)) => {
                let key = SessionKey::Thread(name.clone());
                if !self.open.contains(&key) {
                    return vec![Effect::Refuse(format!("{key} is not open"))];
                }
                if self.busy.contains(&key) {
                    return vec![Effect::Refuse(format!("{key} is busy"))];
                }
                match self.closes.reserve(&name) {
                    Ok(()) => vec![Effect::GateClose(name)],
                    Err(refusal) => vec![Effect::Refuse(refusal)],
                }
            }
            (_, Input::CloseThread(_)) => {
                vec![Effect::Refuse("ralph serve is shutting down".to_string())]
            }
            (_, Input::CloseFailed(name) | Input::Settled(name)) => {
                self.closes.release(&name);
                self.drain()
            }
            (_, Input::CloseMarked { name, auto }) => {
                let key = SessionKey::Thread(name.clone());
                self.open.retain(|open| *open != key);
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
                    Err(refusal) => vec![Effect::Refuse(refusal)],
                }
            }
            (_, Input::Consent { .. }) => {
                vec![Effect::Refuse("ralph serve is shutting down".to_string())]
            }
            (phase, Input::Closed(key)) => {
                let before = self.open.len();
                self.open.retain(|open| *open != key);
                self.busy.retain(|busy| *busy != key);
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
        ThreadOp::Ls => None,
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
            vec![Effect::Refuse("ralph serve is shutting down".to_string())]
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
            vec![Effect::Refuse("thread side is not open".to_string())]
        );
    }

    #[test]
    fn send_while_draining_is_refused() {
        let (mut sup, _) = Supervisor::start();
        sup.step(Input::Stop);
        assert_eq!(
            sup.step(Input::Send(SessionKey::Main)),
            vec![Effect::Refuse("ralph serve is shutting down".to_string())]
        );
    }

    #[test]
    fn send_to_busy_session_is_refused() {
        let (mut sup, _) = Supervisor::start();
        sup.step(Input::Send(SessionKey::Main));
        assert_eq!(
            sup.step(Input::Send(SessionKey::Main)),
            vec![Effect::Refuse("main is busy".to_string())]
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
                vec![Effect::Refuse("thread side is busy".to_string())]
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
            vec![Effect::Refuse("thread side is already open".to_string())]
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
    fn open_with_auto_is_refused() {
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
        assert_eq!(
            sup.step(Input::Thread(open(Some(AutoMode::Merge)))),
            vec![Effect::Refuse(
                "auto merge/drop is not supported by serve yet".to_string()
            )]
        );
        assert_eq!(
            sup.step(Input::Thread(open(None))),
            vec![Effect::RunThread(open(None))]
        );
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
            vec![Effect::Refuse("ralph serve is shutting down".to_string())]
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
            vec![Effect::Refuse("main is not running a turn".to_string())]
        );
        assert_eq!(
            sup.step(Input::Cancel(SessionKey::Thread(side()))),
            vec![Effect::Refuse("thread side is not open".to_string())]
        );
    }

    #[test]
    fn cancel_while_draining_is_refused() {
        let (mut sup, _) = Supervisor::start();
        sup.step(Input::Send(SessionKey::Main));
        sup.step(Input::Stop);
        assert_eq!(
            sup.step(Input::Cancel(SessionKey::Main)),
            vec![Effect::Refuse("ralph serve is shutting down".to_string())]
        );
    }

    #[test]
    fn closed_unknown_key_is_ignored() {
        let (mut sup, _) = Supervisor::start();
        sup.step(Input::Closed(SessionKey::Main));
        assert_eq!(sup.step(Input::Closed(SessionKey::Main)), Vec::new());
    }

    fn closing_refusal() -> Vec<Effect> {
        vec![Effect::Refuse("thread side is closing".to_string())]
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
            [Effect::Refuse(_)]
        ));
        assert_eq!(
            sup.step(Input::Send(SessionKey::Thread(side()))),
            closing_refusal()
        );
        sup.step(Input::Settled(side()));
        assert!(matches!(
            sup.step(consent(&offer, Consent::Yes)).as_slice(),
            [Effect::Refuse(_)]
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
            [Effect::Refuse(_)]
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
            [Effect::Refuse(_)]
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
            [Effect::Refuse(_)]
        ));
    }

    #[test]
    fn a_busy_thread_cannot_be_closed() {
        let (mut sup, _) = Supervisor::start();
        assert_eq!(
            sup.step(Input::CloseThread(side())),
            vec![Effect::Refuse("thread side is not open".to_string())]
        );
        let key = SessionKey::Thread(side());
        sup.step(Input::Open(key.clone()));
        sup.step(Input::Send(key));
        assert_eq!(
            sup.step(Input::CloseThread(side())),
            vec![Effect::Refuse("thread side is busy".to_string())]
        );
    }

    fn settling_main(sup: &mut Supervisor) -> Offer {
        let offer = offered(sup);
        sup.step(consent(&offer, Consent::Yes));
        offer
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
}
