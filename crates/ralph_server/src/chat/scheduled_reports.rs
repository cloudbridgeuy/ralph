use crate::watches::locked;
use crate::worker_mcp::Inbox;
use ralph_core::inbox::{Entry, Position};
use ralph_core::schedule_worker::new_scheduled_reports;
use ralph_core::worker::Report;
use std::io;
use std::sync::Mutex;

#[derive(Default)]
pub struct ScheduledReports(Mutex<Vec<Report>>);

impl ScheduledReports {
    pub fn ingest<E>(
        &self,
        take: impl FnOnce() -> Result<Vec<Report>, E>,
    ) -> Result<Vec<Report>, E> {
        let mut known = locked(&self.0);
        let reports = take()?;
        record(&mut known, &reports);
        Ok(reports)
    }

    pub fn drop_report(&self, inbox: &Inbox, position: Position) -> io::Result<Option<Entry>> {
        let mut known = locked(&self.0);
        let dropped = inbox.drop_report(position)?;
        if let Some(entry) = &dropped {
            record(&mut known, std::slice::from_ref(&entry.report));
        }
        Ok(dropped)
    }

    pub fn snapshot(&self) -> Vec<Report> {
        locked(&self.0).clone()
    }
}

fn record(known: &mut Vec<Report>, reports: &[Report]) {
    let fresh = new_scheduled_reports(known, reports);
    known.extend(fresh);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_report_still_reaches_the_scheduler() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = Inbox::new(dir.path().join("inbox"));
        let done = Report {
            worker: "sched-a".to_string(),
            at: "2026-01-01T09:50:00Z".to_string(),
            status: "done".to_string(),
            text: "t".to_string(),
        };
        inbox.post(&done, 0).unwrap();
        let scheduled = ScheduledReports::default();
        scheduled.drop_report(&inbox, "1".parse().unwrap()).unwrap();
        assert_eq!(scheduled.snapshot(), [done]);
    }

    #[test]
    fn the_record_lock_is_held_while_reports_are_taken() {
        let scheduled = ScheduledReports::default();
        let done = Report {
            worker: "sched-a".to_string(),
            at: "2026-01-01T09:50:00Z".to_string(),
            status: "done".to_string(),
            text: "t".to_string(),
        };
        let mut held = false;
        scheduled
            .ingest(|| {
                held = scheduled.0.try_lock().is_err();
                Ok::<_, io::Error>(vec![done.clone()])
            })
            .unwrap();
        assert!(held);
        assert_eq!(scheduled.snapshot(), [done]);
    }
}
