#![cfg_attr(not(test), expect(dead_code, reason = "wired in C3 (GUZ-1999)"))]

use super::idle::{Ended, Wire};
use ralph_server::chat::serve_proto::{ServerMsg, Standing};
use std::error::Error;
use std::sync::mpsc::Receiver;
use std::time::Instant;

#[cfg_attr(test, expect(dead_code, reason = "wired in C3 (GUZ-1999)"))]
pub(super) enum Redial {
    Off,
    Due {
        at: Instant,
        failures: u32,
    },
    InFlight {
        failures: u32,
        landed: Receiver<Landed>,
    },
    GaveUp,
}

#[cfg_attr(test, expect(dead_code, reason = "wired in C3 (GUZ-1999)"))]
pub(super) struct Dialed {
    pub(super) wire: Wire,
    pub(super) before: Vec<ServerMsg>,
    pub(super) standing: Standing,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Failed {
    Retry,
    Stop(String),
}

pub(super) type Landed = Result<Dialed, Failed>;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum RedialStep {
    Wait,
    Spawn,
}

pub(super) fn after_end(_ended: &Ended, _now: Instant) -> Redial {
    Redial::GaveUp
}

pub(super) fn next_step(_redial: &Redial, _now: Instant) -> RedialStep {
    RedialStep::Wait
}

pub(super) fn retry_after(_failures: u32, _now: Instant) -> Redial {
    Redial::GaveUp
}

pub(super) fn failed(_error: &(dyn Error + 'static)) -> Failed {
    Failed::Retry
}

#[cfg(test)]
mod tests {
    use super::super::Loss;
    use super::*;
    use std::io;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn an_ended_wire_starts_one_dial_at_once() {
        let now = Instant::now();
        let redial = after_end(&Ended::ServeClosed, now);
        assert_eq!(next_step(&redial, now), RedialStep::Spawn);
        let broken = after_end(&Ended::Failed("bad frame".into()), now);
        assert_eq!(next_step(&broken, now), RedialStep::Wait);
    }

    #[test]
    fn no_second_dial_starts_while_one_is_in_flight() {
        let now = Instant::now();
        let (_sender, landed) = mpsc::channel();
        let in_flight = Redial::InFlight {
            failures: 0,
            landed,
        };
        assert_eq!(
            next_step(&in_flight, now + Duration::from_secs(60)),
            RedialStep::Wait
        );
    }

    #[test]
    fn a_failed_dial_waits_longer_each_time_up_to_five_seconds() {
        let now = Instant::now();
        let waits: Vec<u128> = (0..7)
            .map(|failures| match retry_after(failures, now) {
                Redial::Due { at, failures: next } if next == failures + 1 => {
                    at.duration_since(now).as_millis()
                }
                _ => 0,
            })
            .collect();
        assert_eq!(waits, [250, 500, 1000, 2000, 4000, 5000, 5000]);
        let later = retry_after(0, now);
        assert_eq!(next_step(&later, now), RedialStep::Wait);
        assert_eq!(
            next_step(&later, now + Duration::from_millis(250)),
            RedialStep::Spawn
        );
    }

    #[test]
    fn a_dial_that_fails_for_good_stops_until_the_next_command() {
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        assert_eq!(failed(&denied), Failed::Stop(denied.to_string()));
        for kind in [io::ErrorKind::NotFound, io::ErrorKind::ConnectionRefused] {
            assert_eq!(failed(&io::Error::from(kind)), Failed::Retry, "{kind:?}");
        }
        assert_eq!(failed(&Loss::Unanswered), Failed::Retry);
        let far = Instant::now() + Duration::from_secs(3600);
        assert_eq!(next_step(&Redial::GaveUp, far), RedialStep::Wait);
    }
}
