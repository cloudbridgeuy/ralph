use crate::chat_status::Status;
use crate::status_segments::{Kind, Segment};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Hold,
    Nap,
    Inbox,
    Work,
    Idle,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Hold => "HOLD",
            Mode::Nap => "NAP",
            Mode::Inbox => "INBOX",
            Mode::Work => "WORK",
            Mode::Idle => "IDLE",
        }
    }
}

pub fn mode(status: &Status) -> Mode {
    if status.hold.is_some() {
        Mode::Hold
    } else if status.napping {
        Mode::Nap
    } else if status.unread > 0 {
        Mode::Inbox
    } else if status.queue.is_some_and(|queue| queue.running)
        || status.workers.iter().any(|w| w.is_running())
        || !status.watches.is_empty()
    {
        Mode::Work
    } else {
        Mode::Idle
    }
}

fn timed(mut segments: Vec<Segment>, mode: Mode, label: String) -> Vec<Segment> {
    for segment in &mut segments {
        if matches!(segment.kind, Kind::Mode(_)) {
            segment.kind = Kind::Mode(mode);
            segment.variants = vec![format!("{} {label}", mode.label())];
        }
    }
    segments
}

pub fn busy(segments: Vec<Segment>, seconds: u64) -> Vec<Segment> {
    timed(segments, Mode::Work, format!("{seconds}s"))
}

pub fn holding(segments: Vec<Segment>, seconds: u64) -> Vec<Segment> {
    timed(
        segments,
        Mode::Hold,
        crate::chat_hold_progress::elapsed_label(seconds),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_hold::HoldFilter;
    use crate::chat_status::{WatchState, WorkerActivity, WorkerState};
    use crate::worker::{ReportKind, ReportStatus};
    use crate::workers_view::RowState;

    fn worker(state: WorkerActivity) -> WorkerState {
        WorkerState {
            id: "w".into(),
            state: RowState::Live(state),
        }
    }

    fn watch() -> WatchState {
        WatchState {
            id: "t".into(),
            left: None,
        }
    }

    #[test]
    fn empty_status_is_idle() {
        assert_eq!(mode(&Status::default()), Mode::Idle);
    }

    #[test]
    fn napping_is_nap() {
        let status = Status {
            napping: true,
            ..Status::default()
        };
        assert_eq!(mode(&status), Mode::Nap);
    }

    #[test]
    fn holding_is_hold() {
        let status = Status {
            hold: Some(HoldFilter::Any),
            ..Status::default()
        };
        assert_eq!(mode(&status), Mode::Hold);
    }

    #[test]
    fn hold_beats_nap_inbox_and_work() {
        let status = Status {
            hold: Some(HoldFilter::Source("w1".into())),
            napping: true,
            unread: 3,
            workers: vec![worker(WorkerActivity::Running)],
            watches: vec![watch()],
            ..Status::default()
        };
        assert_eq!(mode(&status), Mode::Hold);
    }

    #[test]
    fn unread_is_inbox() {
        let status = Status {
            unread: 1,
            ..Status::default()
        };
        assert_eq!(mode(&status), Mode::Inbox);
    }

    #[test]
    fn running_or_busy_worker_is_work() {
        for state in [WorkerActivity::Running, WorkerActivity::Busy] {
            let status = Status {
                workers: vec![worker(state)],
                ..Status::default()
            };
            assert_eq!(mode(&status), Mode::Work);
        }
    }

    #[test]
    fn watch_alone_is_work() {
        let status = Status {
            watches: vec![watch()],
            ..Status::default()
        };
        assert_eq!(mode(&status), Mode::Work);
    }

    #[test]
    fn finished_idle_and_blocked_workers_are_not_work() {
        for state in [
            WorkerActivity::Reported(ReportKind::Worker(ReportStatus::Done)),
            WorkerActivity::Idle,
            WorkerActivity::Reported(ReportKind::Worker(ReportStatus::Blocked)),
            WorkerActivity::Reported(ReportKind::Worker(ReportStatus::Question)),
        ] {
            let status = Status {
                workers: vec![worker(state)],
                ..Status::default()
            };
            assert_eq!(mode(&status), Mode::Idle);
        }
    }

    #[test]
    fn nap_beats_inbox_and_work() {
        let status = Status {
            napping: true,
            unread: 3,
            workers: vec![worker(WorkerActivity::Running)],
            watches: vec![watch()],
            ..Status::default()
        };
        assert_eq!(mode(&status), Mode::Nap);
    }

    #[test]
    fn inbox_beats_work() {
        let status = Status {
            unread: 1,
            workers: vec![worker(WorkerActivity::Running)],
            watches: vec![watch()],
            ..Status::default()
        };
        assert_eq!(mode(&status), Mode::Inbox);
    }

    #[test]
    fn labels_are_upper_case_names() {
        assert_eq!(Mode::Hold.label(), "HOLD");
        assert_eq!(Mode::Nap.label(), "NAP");
        assert_eq!(Mode::Inbox.label(), "INBOX");
        assert_eq!(Mode::Work.label(), "WORK");
        assert_eq!(Mode::Idle.label(), "IDLE");
    }

    #[test]
    fn a_running_turn_is_work_and_never_idle() {
        let status = Status {
            queue: Some(crate::status_queue::QueueCell {
                running: true,
                count: 0,
                held: false,
            }),
            ..Status::default()
        };
        assert_eq!(mode(&status), Mode::Work);
    }
}
