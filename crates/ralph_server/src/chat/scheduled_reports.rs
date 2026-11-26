use crate::watches::locked;
use ralph_core::schedule_worker::new_scheduled_reports;
use ralph_core::worker::Report;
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
        let fresh = new_scheduled_reports(&known, &reports);
        known.extend(fresh);
        Ok(reports)
    }

    pub fn snapshot(&self) -> Vec<Report> {
        locked(&self.0).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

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
