use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::time::Duration;

pub const EVENT_LOG_MAX_FRAMES: usize = 256;
pub const EVENT_LOG_MAX_BYTES: usize = 2 * 1024 * 1024;
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
pub const PING_INTERVAL: Duration = Duration::from_secs(5);
pub const LIVENESS_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ServeId {
    pub generation: u64,
    pub nonce: u64,
}

impl ServeId {
    pub const fn new(generation: u64, nonce: u64) -> Self {
        Self { generation, nonce }
    }
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct EventSeq(pub u64);

impl EventSeq {
    pub const ZERO: Self = Self(0);

    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }

    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PingToken(pub u64);

impl PingToken {
    pub const fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplayOutcome {
    Complete,
    Truncated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LivenessConfig {
    pub heartbeat_interval: Duration,
    pub ping_interval: Duration,
    pub timeout: Duration,
}

impl Default for LivenessConfig {
    fn default() -> Self {
        Self {
            heartbeat_interval: HEARTBEAT_INTERVAL,
            ping_interval: PING_INTERVAL,
            timeout: LIVENESS_TIMEOUT,
        }
    }
}

impl LivenessConfig {
    pub fn with_timeout(timeout: Duration) -> Self {
        Self {
            heartbeat_interval: timeout / 3,
            ping_interval: timeout / 3,
            timeout,
        }
    }

    pub fn expired(&self, silence: Duration) -> bool {
        silence >= self.timeout
    }

    pub fn heartbeat_due(&self, elapsed: Duration) -> bool {
        elapsed >= self.heartbeat_interval
    }

    pub fn ping_due(&self, elapsed: Duration) -> bool {
        elapsed >= self.ping_interval
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaySlice<E> {
    pub events: Vec<(EventSeq, E)>,
    pub head: EventSeq,
    pub outcome: ReplayOutcome,
}

pub struct EventLog<E> {
    entries: VecDeque<(EventSeq, usize, E)>,
    first_kept: EventSeq,
    head: EventSeq,
    bytes: usize,
    max_frames: usize,
    max_bytes: usize,
}

impl<E> Default for EventLog<E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<E> EventLog<E> {
    pub fn new() -> Self {
        Self::with_limits(EVENT_LOG_MAX_FRAMES, EVENT_LOG_MAX_BYTES)
    }

    pub fn with_limits(max_frames: usize, max_bytes: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            first_kept: EventSeq(1),
            head: EventSeq::ZERO,
            bytes: 0,
            max_frames,
            max_bytes,
        }
    }

    pub fn head(&self) -> EventSeq {
        self.head
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn push(&mut self, bytes: usize, event: E) -> EventSeq {
        let seq = self.head.next();
        self.head = seq;
        self.bytes = self.bytes.saturating_add(bytes);
        self.entries.push_back((seq, bytes, event));
        while self.entries.len() > self.max_frames || self.bytes > self.max_bytes {
            let Some((dropped_seq, dropped_bytes, _)) = self.entries.pop_front() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(dropped_bytes);
            self.first_kept = dropped_seq.next();
        }
        seq
    }
}

impl<E: Clone> EventLog<E> {
    pub fn since(&self, after: EventSeq) -> ReplaySlice<E> {
        if after == self.head {
            return ReplaySlice {
                events: Vec::new(),
                head: self.head,
                outcome: ReplayOutcome::Complete,
            };
        }
        if after > self.head {
            return ReplaySlice {
                events: Vec::new(),
                head: self.head,
                outcome: ReplayOutcome::Truncated,
            };
        }
        let outcome = if after.next() < self.first_kept {
            ReplayOutcome::Truncated
        } else {
            ReplayOutcome::Complete
        };
        let events = self
            .entries
            .iter()
            .filter(|(seq, _, _)| *seq > after)
            .map(|(seq, _, event)| (*seq, event.clone()))
            .collect();
        ReplaySlice {
            events,
            head: self.head,
            outcome,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_liveness_window_keeps_the_default_ratio_of_pings_and_heartbeats() {
        assert_eq!(
            LivenessConfig::with_timeout(LIVENESS_TIMEOUT),
            LivenessConfig::default()
        );
        let short = LivenessConfig::with_timeout(Duration::from_millis(600));
        assert_eq!(short.ping_interval, Duration::from_millis(200));
        assert_eq!(short.heartbeat_interval, Duration::from_millis(200));
    }

    #[test]
    fn event_log_evicts_oldest_over_frame_and_byte_caps_and_marks_truncated() {
        let mut log = EventLog::with_limits(2, 10);
        let s1 = log.push(4, "a");
        let s2 = log.push(4, "b");
        let s3 = log.push(4, "c");
        assert_eq!((s1, s2, s3), (EventSeq(1), EventSeq(2), EventSeq(3)));
        assert_eq!((log.len(), log.bytes()), (2, 8));

        let slice = log.since(EventSeq::ZERO);
        assert_eq!(slice.outcome, ReplayOutcome::Truncated);
        assert_eq!(slice.events, vec![(EventSeq(2), "b"), (EventSeq(3), "c")]);
        assert_eq!(slice.head, EventSeq(3));

        let exact = log.since(EventSeq(1));
        assert_eq!(exact.outcome, ReplayOutcome::Complete);
        assert_eq!(exact.events, vec![(EventSeq(2), "b"), (EventSeq(3), "c")]);

        let s4 = log.push(7, "d");
        assert_eq!(s4, EventSeq(4));
        assert_eq!((log.len(), log.bytes()), (1, 7));
        let byte_cut = log.since(EventSeq(2));
        assert_eq!(byte_cut.outcome, ReplayOutcome::Truncated);
        assert_eq!(byte_cut.events, vec![(EventSeq(4), "d")]);
    }

    #[test]
    fn event_log_handles_empty_caught_up_ahead_and_oversized_entry() {
        let mut log = EventLog::<&str>::with_limits(4, 8);
        assert!(log.is_empty());
        assert_eq!(
            log.since(EventSeq::ZERO),
            ReplaySlice {
                events: Vec::new(),
                head: EventSeq::ZERO,
                outcome: ReplayOutcome::Complete,
            }
        );
        assert_eq!(log.since(EventSeq(5)).outcome, ReplayOutcome::Truncated);

        let s1 = log.push(16, "oversized");
        assert_eq!(s1, EventSeq(1));
        assert!(log.is_empty());
        assert_eq!(log.since(EventSeq::ZERO).outcome, ReplayOutcome::Truncated);
        assert_eq!(log.since(EventSeq(1)).outcome, ReplayOutcome::Complete);
    }

    #[test]
    fn default_liveness_config_uses_five_second_cadence_and_fifteen_second_timeout() {
        let cfg = LivenessConfig::default();
        assert!(!cfg.heartbeat_due(Duration::from_secs(4)));
        assert!(cfg.heartbeat_due(Duration::from_secs(5)));
        assert!(!cfg.ping_due(Duration::from_secs(4)));
        assert!(cfg.ping_due(Duration::from_secs(5)));
        assert!(!cfg.expired(Duration::from_secs(14)));
        assert!(cfg.expired(Duration::from_secs(15)));
    }
}
