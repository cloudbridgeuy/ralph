use super::ExitEvidence;
use std::fmt;
use std::time::{Duration, Instant};

pub const CLAUDE_READY_TIMEOUT: Duration = Duration::from_secs(150);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildProbe {
    Running,
    ExitedUnreaped,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ChildWatch {
    #[default]
    Running,
    Exited {
        first_seen: Instant,
    },
}

impl ChildWatch {
    pub fn observe(self, probe: ChildProbe, now: Instant) -> Self {
        match (self, probe) {
            (Self::Running, ChildProbe::ExitedUnreaped) => Self::Exited { first_seen: now },
            (watch, _) => watch,
        }
    }

    pub fn evidence(self, now: Instant) -> Option<ExitEvidence> {
        match self {
            Self::Running => None,
            Self::Exited { first_seen } => Some(ExitEvidence::ChildExited {
                held_for: now.saturating_duration_since(first_seen),
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitSession(String);

impl InitSession {
    pub fn into_id(self) -> String {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitRejection(String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InitSignal {
    Accepted(InitSession),
    Rejected(InitRejection),
    StreamClosed,
}

impl From<Result<String, String>> for InitSignal {
    fn from(status: Result<String, String>) -> Self {
        match status {
            Ok(session) => Self::Accepted(InitSession(session)),
            Err(problem) => Self::Rejected(InitRejection(problem)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupFacts {
    pub init: Option<InitSignal>,
    pub child: Option<ExitEvidence>,
    pub waited: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartFailure {
    Rejected(InitRejection),
    ExitedBeforeReady,
    NotReady { after: Duration },
}

impl fmt::Display for StartFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rejected(InitRejection(problem)) => f.write_str(problem),
            Self::ExitedBeforeReady => f.write_str("claude exited before it was ready"),
            Self::NotReady { after } => {
                write!(f, "claude was not ready after {}s", after.as_secs())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadyStep {
    Wait,
    Ready(InitSession),
    Fail(StartFailure),
}

pub fn start_step(startup: StartupFacts) -> ReadyStep {
    match startup.init {
        Some(InitSignal::Accepted(session)) => ReadyStep::Ready(session),
        Some(InitSignal::Rejected(rejection)) => ReadyStep::Fail(StartFailure::Rejected(rejection)),
        Some(InitSignal::StreamClosed) => ReadyStep::Fail(StartFailure::ExitedBeforeReady),
        None if startup.child.is_some_and(ExitEvidence::is_final) => {
            ReadyStep::Fail(StartFailure::ExitedBeforeReady)
        }
        None if startup.waited >= CLAUDE_READY_TIMEOUT => ReadyStep::Fail(StartFailure::NotReady {
            after: CLAUDE_READY_TIMEOUT,
        }),
        None => ReadyStep::Wait,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::EXIT_DRAIN_GRACE;

    #[test]
    fn start_waits_past_two_minutes_and_fails_at_the_ready_timeout() {
        let waiting = |waited| {
            start_step(StartupFacts {
                init: None,
                child: None,
                waited,
            })
        };
        assert!(CLAUDE_READY_TIMEOUT > Duration::from_secs(120));
        assert_eq!(waiting(Duration::from_secs(120)), ReadyStep::Wait);
        assert_eq!(
            waiting(CLAUDE_READY_TIMEOUT - Duration::from_millis(1)),
            ReadyStep::Wait
        );
        let failed = StartFailure::NotReady {
            after: CLAUDE_READY_TIMEOUT,
        };
        assert_eq!(
            waiting(CLAUDE_READY_TIMEOUT),
            ReadyStep::Fail(failed.clone())
        );
        assert_eq!(failed.to_string(), "claude was not ready after 150s");
    }

    #[test]
    fn a_child_exit_before_ready_fails_the_start_after_the_drain_grace() {
        let silent = |held_for| {
            start_step(StartupFacts {
                init: None,
                child: Some(ExitEvidence::ChildExited { held_for }),
                waited: held_for,
            })
        };
        assert_eq!(
            silent(EXIT_DRAIN_GRACE - Duration::from_millis(1)),
            ReadyStep::Wait
        );
        assert_eq!(
            silent(EXIT_DRAIN_GRACE),
            ReadyStep::Fail(StartFailure::ExitedBeforeReady)
        );
    }

    #[test]
    fn held_time_counts_from_the_first_exit_sighting() {
        let start = Instant::now();
        let later = start + EXIT_DRAIN_GRACE;
        let watch = ChildWatch::default().observe(ChildProbe::Running, start);
        assert_eq!(watch.evidence(later), None);
        let watch = watch
            .observe(ChildProbe::ExitedUnreaped, start)
            .observe(ChildProbe::ExitedUnreaped, later);
        assert_eq!(
            watch.evidence(later),
            Some(ExitEvidence::ChildExited {
                held_for: EXIT_DRAIN_GRACE
            })
        );
    }
}
