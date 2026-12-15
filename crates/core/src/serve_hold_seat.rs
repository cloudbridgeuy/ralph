use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;
use std::time::{Duration, Instant};

pub const HOLD_REBIND_GRACE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoldId(pub NonZeroU64);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sitter(u64);

#[derive(Debug, PartialEq, Eq)]
pub enum Claim<J> {
    Taken(J, Sitter),
    Yielding,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parked {
    Wait,
    Moved,
    Expired,
}

#[derive(Debug)]
pub struct HoldSeat<J> {
    sitter: Sitter,
    hold: Option<HoldId>,
    wanted: bool,
    parked: Option<(J, Instant)>,
}

impl<J> Default for HoldSeat<J> {
    fn default() -> Self {
        Self {
            sitter: Sitter::default(),
            hold: None,
            wanted: false,
            parked: None,
        }
    }
}

impl<J> HoldSeat<J> {
    pub fn sit(&mut self, id: HoldId) -> Sitter {
        self.sitter = Sitter(self.sitter.0 + 1);
        self.hold = Some(id);
        self.wanted = false;
        self.parked = None;
        self.sitter
    }

    pub fn wanted(&self, who: Sitter) -> bool {
        self.sitter == who && self.wanted
    }

    pub fn park(&mut self, who: Sitter, job: J, until: Instant) {
        if self.sitter == who {
            self.parked = Some((job, until));
        }
    }

    pub fn claim(&mut self, id: HoldId) -> Claim<J> {
        if self.hold != Some(id) {
            return Claim::Unknown;
        }
        match self.parked.take() {
            Some((job, _)) => Claim::Taken(job, self.sit(id)),
            None => {
                self.wanted = true;
                Claim::Yielding
            }
        }
    }

    pub fn parked(&mut self, who: Sitter, now: Instant) -> Parked {
        match &self.parked {
            _ if self.sitter != who => Parked::Moved,
            Some((_, until)) if now < *until => Parked::Wait,
            _ => {
                self.leave(who);
                Parked::Expired
            }
        }
    }

    pub fn leave(&mut self, who: Sitter) -> bool {
        let owns = self.sitter == who;
        if owns {
            self.hold = None;
            self.parked = None;
        }
        owns
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hold(id: u64) -> HoldId {
        HoldId(NonZeroU64::new(id).unwrap())
    }

    fn taken(claim: Claim<&'static str>) -> Sitter {
        match claim {
            Claim::Taken("job", sitter) => sitter,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_resume_makes_the_sitting_thread_yield() {
        let now = Instant::now();
        let mut seat = HoldSeat::default();
        let first = seat.sit(hold(7));
        assert!(!seat.wanted(first));
        assert_eq!(seat.claim(hold(7)), Claim::Yielding);
        assert!(seat.wanted(first));
        seat.park(first, "job", now + HOLD_REBIND_GRACE);
        let second = taken(seat.claim(hold(7)));
        assert_eq!(seat.parked(first, now), Parked::Moved);
        assert!(!seat.wanted(second));
    }

    #[test]
    fn the_last_resume_owns_the_hold() {
        let now = Instant::now();
        let mut seat = HoldSeat::default();
        let first = seat.sit(hold(7));
        seat.park(first, "job", now + HOLD_REBIND_GRACE);
        let second = taken(seat.claim(hold(7)));
        assert_eq!(seat.claim(hold(7)), Claim::Yielding);
        assert!(seat.wanted(second));
        seat.park(second, "job", now + HOLD_REBIND_GRACE);
        let third = taken(seat.claim(hold(7)));
        assert_eq!(seat.parked(second, now), Parked::Moved);
        assert!(seat.leave(third));
    }

    #[test]
    fn an_old_sitter_never_frees_a_newer_hold() {
        let now = Instant::now();
        let mut seat = HoldSeat::default();
        let first = seat.sit(hold(7));
        seat.park(first, "job", now);
        let second = taken(seat.claim(hold(7)));
        seat.park(second, "job", now + HOLD_REBIND_GRACE);
        assert_eq!(seat.parked(first, now), Parked::Moved);
        assert!(!seat.leave(first));
        assert_eq!(seat.parked(second, now), Parked::Wait);
        assert!(seat.leave(second));
    }

    #[test]
    fn a_parked_hold_expires_once_and_then_is_unknown() {
        let now = Instant::now();
        let mut seat = HoldSeat::default();
        let first = seat.sit(hold(7));
        seat.park(first, "job", now + HOLD_REBIND_GRACE);
        let early = HOLD_REBIND_GRACE - Duration::from_millis(1);
        assert_eq!(seat.parked(first, now + early), Parked::Wait);
        assert_eq!(seat.parked(first, now + HOLD_REBIND_GRACE), Parked::Expired);
        assert_eq!(seat.claim(hold(7)), Claim::Unknown);
    }

    #[test]
    fn a_hold_that_ended_or_has_another_id_is_unknown() {
        let mut seat = HoldSeat::<&str>::default();
        let first = seat.sit(hold(7));
        assert_eq!(seat.claim(hold(8)), Claim::Unknown);
        assert!(!seat.wanted(first));
        assert!(seat.leave(first));
        assert_eq!(seat.claim(hold(7)), Claim::Unknown);
    }
}
