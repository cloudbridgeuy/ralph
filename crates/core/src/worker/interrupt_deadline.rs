use std::time::{Duration, Instant};

pub const INTERRUPT_GRACE: Duration = Duration::from_secs(10);
pub const KILL_GRACE: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pending {
    pub turn: u64,
    pub sent_at: Instant,
}

pub fn escalation_due(
    pending: &Pending,
    now: Instant,
    running: Option<u64>,
    grace: Duration,
) -> bool {
    running == Some(pending.turn) && now.saturating_duration_since(pending.sent_at) >= grace
}

pub fn track(pending: Option<Pending>, interrupted: Option<u64>, now: Instant) -> Option<Pending> {
    let turn = interrupted?;
    match pending {
        Some(pending) if pending.turn == turn => Some(pending),
        _ => Some(Pending { turn, sent_at: now }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::HANDOFF_TIMEOUT;

    const GRACE: Duration = Duration::from_secs(10);

    fn pending(start: Instant) -> Pending {
        Pending {
            turn: 3,
            sent_at: start + Duration::from_secs(5),
        }
    }

    #[test]
    fn escalation_waits_until_grace_for_the_same_turn() {
        let start = Instant::now();
        let sent = pending(start);
        let early = start + Duration::from_secs(14);
        let due = start + Duration::from_secs(15);
        assert!(!escalation_due(&sent, early, Some(3), GRACE));
        assert!(escalation_due(&sent, due, Some(3), GRACE));
        assert!(!escalation_due(&sent, start, Some(3), GRACE));
    }

    #[test]
    fn a_new_turn_after_the_interrupt_never_escalates() {
        let start = Instant::now();
        let sent = pending(start);
        let late = start + Duration::from_secs(60);
        assert!(!escalation_due(&sent, late, Some(4), GRACE));
        assert!(!escalation_due(&sent, late, None, GRACE));
    }

    #[test]
    fn track_restarts_the_clock_only_for_a_new_turn() {
        let start = Instant::now();
        let later = start + Duration::from_secs(4);
        let first = track(None, Some(3), start);
        assert_eq!(first.map(|p| (p.turn, p.sent_at)), Some((3, start)));
        assert_eq!(track(first, Some(3), later), first);
        let next = track(first, Some(4), later);
        assert_eq!(next.map(|p| (p.turn, p.sent_at)), Some((4, later)));
        assert_eq!(track(first, None, later), None);
    }

    #[test]
    fn grace_plus_kill_fits_the_chat_wait() {
        assert!(INTERRUPT_GRACE + KILL_GRACE < HANDOFF_TIMEOUT);
    }
}
