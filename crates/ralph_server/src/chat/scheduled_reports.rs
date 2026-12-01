use crate::watches::locked;
use crate::worker_mcp::{Dropped, Inbox};
use ralph_core::inbox::{Entry, Pick};
use ralph_core::schedule_worker::new_scheduled_reports;
use ralph_core::worker::{Report, WorkerId};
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

    pub fn drop_report(&self, inbox: &Inbox, pick: Pick) -> io::Result<Option<Entry>> {
        let mut known = locked(&self.0);
        let dropped = inbox.drop_report(pick)?;
        if let Some(entry) = &dropped {
            record(&mut known, std::slice::from_ref(&entry.report));
        }
        Ok(dropped)
    }

    pub fn drop_worker(&self, inbox: &Inbox, worker: &WorkerId) -> io::Result<usize> {
        let mut known = locked(&self.0);
        let Dropped { entries, logged } = inbox.drop_worker(worker)?;
        let reports: Vec<Report> = entries.into_iter().map(|entry| entry.report).collect();
        record(&mut known, &reports);
        logged.map(|()| reports.len())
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

    fn done_report() -> Report {
        Report::from_worker(
            &WorkerId::parse("sched-a").unwrap(),
            chrono::DateTime::UNIX_EPOCH,
            ralph_core::worker::ReportStatus::Done,
            "t".to_string(),
        )
    }

    #[test]
    fn abandoned_reports_still_reach_the_scheduler() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = Inbox::new(dir.path().join("inbox"));
        let done = done_report();
        inbox.post(&done, 0).unwrap();
        let scheduled = ScheduledReports::default();
        let worker = WorkerId::parse("sched-a").unwrap();
        assert_eq!(scheduled.drop_worker(&inbox, &worker).unwrap(), 1);
        assert_eq!(scheduled.snapshot(), [done]);
    }

    #[test]
    fn a_failed_drop_log_still_records_the_removed_reports() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("inbox-drops.jsonl")).unwrap();
        let inbox = Inbox::new(dir.path().join("inbox"));
        let done = done_report();
        inbox.post(&done, 0).unwrap();
        let scheduled = ScheduledReports::default();
        let worker = WorkerId::parse("sched-a").unwrap();
        assert!(scheduled.drop_worker(&inbox, &worker).is_err());
        assert_eq!(scheduled.snapshot(), [done]);
    }

    #[test]
    fn a_dropped_report_still_reaches_the_scheduler() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = Inbox::new(dir.path().join("inbox"));
        let done = done_report();
        inbox.post(&done, 0).unwrap();
        let scheduled = ScheduledReports::default();
        scheduled
            .drop_report(&inbox, Pick::At("1".parse().unwrap()))
            .unwrap();
        assert_eq!(scheduled.snapshot(), [done]);
    }

    #[test]
    fn the_record_lock_is_held_while_reports_are_taken() {
        let scheduled = ScheduledReports::default();
        let done = done_report();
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
