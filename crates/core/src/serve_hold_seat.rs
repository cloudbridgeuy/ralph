use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;
use std::time::{Duration, Instant};

pub const HOLD_REBIND_GRACE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoldId(pub NonZeroU64);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sitter(u64);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ResumeNumber(pub u64);

impl ResumeNumber {
    pub fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldReport {
    Kept,
    Read,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Claim<J> {
    Taken(J, Sitter),
    Moved,
    Gone(HoldReport),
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
    newest: ResumeNumber,
    read: Option<HoldId>,
}

impl<J> Default for HoldSeat<J> {
    fn default() -> Self {
        Self {
            sitter: Sitter::default(),
            hold: None,
            wanted: false,
            parked: None,
            newest: ResumeNumber::default(),
            read: None,
        }
    }
}

impl<J> HoldSeat<J> {
    pub fn sit(&mut self, id: HoldId) -> Sitter {
        if self.hold != Some(id) {
            self.newest = ResumeNumber::default();
        }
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

    pub fn claim(&mut self, id: HoldId, number: ResumeNumber) -> Option<Claim<J>> {
        if self.hold != Some(id) {
            return Some(Claim::Gone(match self.read == Some(id) {
                true => HoldReport::Read,
                false => HoldReport::Kept,
            }));
        }
        if number < self.newest {
            return Some(Claim::Moved);
        }
        self.newest = number;
        match self.parked.take() {
            Some((job, _)) => Some(Claim::Taken(job, self.sit(id))),
            None => {
                self.wanted = true;
                None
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

    pub fn start_turn(&mut self, who: Sitter) {
        let hold = self.hold;
        if self.leave(who) {
            self.read = hold;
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

    fn resume(seat: &mut HoldSeat<&'static str>, id: u64) -> Option<Claim<&'static str>> {
        let number = seat.newest.next();
        seat.claim(hold(id), number)
    }

    fn taken(claim: Option<Claim<&'static str>>) -> Sitter {
        match claim {
            Some(Claim::Taken("job", sitter)) => sitter,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_resume_makes_the_sitting_thread_yield() {
        let now = Instant::now();
        let mut seat = HoldSeat::default();
        let first = seat.sit(hold(7));
        assert!(!seat.wanted(first));
        assert_eq!(resume(&mut seat, 7), None);
        assert!(seat.wanted(first));
        seat.park(first, "job", now + HOLD_REBIND_GRACE);
        let second = taken(resume(&mut seat, 7));
        assert_eq!(seat.parked(first, now), Parked::Moved);
        assert!(!seat.wanted(second));
    }

    #[test]
    fn the_last_resume_owns_the_hold() {
        let now = Instant::now();
        let mut seat = HoldSeat::default();
        let first = seat.sit(hold(7));
        seat.park(first, "job", now + HOLD_REBIND_GRACE);
        let second = taken(resume(&mut seat, 7));
        assert_eq!(resume(&mut seat, 7), None);
        assert!(seat.wanted(second));
        seat.park(second, "job", now + HOLD_REBIND_GRACE);
        let third = taken(resume(&mut seat, 7));
        assert_eq!(seat.parked(second, now), Parked::Moved);
        assert!(seat.leave(third));
    }

    #[test]
    fn an_older_waiting_resume_never_takes_the_hold_back() {
        let until = Instant::now() + HOLD_REBIND_GRACE;
        let mut seat = HoldSeat::default();
        let first = seat.sit(hold(7));
        let (older, newer) = (ResumeNumber(1), ResumeNumber(2));
        assert_eq!(seat.claim(hold(7), older), None);
        assert_eq!(seat.claim(hold(7), newer), None);
        seat.park(first, "job", until);
        assert_eq!(seat.claim(hold(7), older), Some(Claim::Moved));
        let second = taken(seat.claim(hold(7), newer));
        assert_eq!(seat.claim(hold(7), older), Some(Claim::Moved));
        assert!(!seat.wanted(second));
    }

    #[test]
    fn a_claim_after_the_report_turn_says_the_report_was_read() {
        let mut seat = HoldSeat::default();
        let first = seat.sit(hold(7));
        assert_eq!(resume(&mut seat, 7), None);
        seat.start_turn(first);
        assert_eq!(resume(&mut seat, 7), Some(Claim::Gone(HoldReport::Read)));
        let second = seat.sit(hold(8));
        seat.leave(second);
        assert_eq!(resume(&mut seat, 8), Some(Claim::Gone(HoldReport::Kept)));
        assert_eq!(resume(&mut seat, 7), Some(Claim::Gone(HoldReport::Read)));
    }

    #[test]
    fn an_old_sitter_never_frees_a_newer_hold() {
        let now = Instant::now();
        let mut seat = HoldSeat::default();
        let first = seat.sit(hold(7));
        seat.park(first, "job", now);
        let second = taken(resume(&mut seat, 7));
        seat.park(second, "job", now + HOLD_REBIND_GRACE);
        assert_eq!(seat.parked(first, now), Parked::Moved);
        assert!(!seat.leave(first));
        assert_eq!(seat.parked(second, now), Parked::Wait);
        assert!(seat.leave(second));
    }

    #[test]
    fn a_parked_hold_expires_once_and_then_is_gone() {
        let now = Instant::now();
        let mut seat = HoldSeat::default();
        let first = seat.sit(hold(7));
        seat.park(first, "job", now + HOLD_REBIND_GRACE);
        let early = HOLD_REBIND_GRACE - Duration::from_millis(1);
        assert_eq!(seat.parked(first, now + early), Parked::Wait);
        assert_eq!(seat.parked(first, now + HOLD_REBIND_GRACE), Parked::Expired);
        assert_eq!(resume(&mut seat, 7), Some(Claim::Gone(HoldReport::Kept)));
    }

    #[test]
    fn a_hold_that_ended_or_has_another_id_is_gone() {
        let mut seat = HoldSeat::<&str>::default();
        let first = seat.sit(hold(7));
        assert_eq!(resume(&mut seat, 8), Some(Claim::Gone(HoldReport::Kept)));
        assert!(!seat.wanted(first));
        assert!(seat.leave(first));
        assert_eq!(resume(&mut seat, 7), Some(Claim::Gone(HoldReport::Kept)));
    }
}
