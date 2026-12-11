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
    fn grace_plus_kill_fits_the_chat_wait() {
        assert!(INTERRUPT_GRACE + KILL_GRACE < HANDOFF_TIMEOUT);
    }
}
