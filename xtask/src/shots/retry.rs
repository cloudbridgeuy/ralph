#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    Transient,
    Fatal,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Retry {
    Again,
    GiveUp,
}

pub fn retry_decision(kind: FailureKind, attempt: u32, max: u32) -> Retry {
    if kind != FailureKind::Fatal && attempt < max {
        Retry::Again
    } else {
        Retry::GiveUp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_transient_failure_retries_until_the_last_attempt() {
        assert_eq!(retry_decision(FailureKind::Transient, 1, 3), Retry::Again);
        assert_eq!(retry_decision(FailureKind::Transient, 2, 3), Retry::Again);
        assert_eq!(retry_decision(FailureKind::Transient, 3, 3), Retry::GiveUp);
        assert_eq!(retry_decision(FailureKind::Transient, 4, 3), Retry::GiveUp);
    }

    #[test]
    fn a_fatal_failure_never_retries() {
        assert_eq!(retry_decision(FailureKind::Fatal, 1, 3), Retry::GiveUp);
    }

    #[test]
    fn a_single_attempt_budget_never_retries() {
        assert_eq!(retry_decision(FailureKind::Transient, 1, 1), Retry::GiveUp);
    }
}
