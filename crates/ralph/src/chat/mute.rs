use chrono::{DateTime, Local, Utc};
use ralph_core::chat_mute::{apply, effective, lapsed, marker, Mute, MuteCommand, MuteMarker};
use ralph_core::inbox_alert::AlertConfig;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[derive(Clone)]
pub(crate) struct Alerts {
    base: AlertConfig,
    mute: Arc<Mutex<Option<Mute>>>,
}

impl Alerts {
    pub(crate) fn new(base: AlertConfig) -> Self {
        Self {
            base,
            mute: Arc::new(Mutex::new(None)),
        }
    }

    #[cfg(test)]
    pub(crate) fn off() -> Self {
        Self::new(AlertConfig {
            sound: false,
            notification: false,
            unknown_focus: Default::default(),
            terminal_status: None,
        })
    }

    fn slot(&self) -> MutexGuard<'_, Option<Mute>> {
        self.mute.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn current(&self) -> AlertConfig {
        effective(&self.base, *self.slot(), Utc::now())
    }

    pub(crate) fn run(&self, command: MuteCommand) -> String {
        let mut slot = self.slot();
        let applied = apply(command, &self.base, *slot, Utc::now(), &Local);
        *slot = applied.mute;
        applied.reply
    }

    pub(crate) fn marker(&self) -> Option<MuteMarker> {
        marker(*self.slot(), Utc::now(), &Local)
    }

    pub(crate) fn expire(&self) -> bool {
        self.expire_at(Utc::now())
    }

    fn expire_at(&self, now: DateTime<Utc>) -> bool {
        let mut slot = self.slot();
        let ended = lapsed(*slot, now);
        if ended {
            *slot = None;
        }
        ended
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use ralph_core::chat_mute::{MuteEnd, MuteScope};

    fn config() -> AlertConfig {
        AlertConfig {
            sound: true,
            notification: true,
            unknown_focus: Default::default(),
            terminal_status: None,
        }
    }

    #[test]
    fn expire_reports_a_lapsed_mute_once() {
        let end = Utc.with_ymd_and_hms(2026, 12, 12, 14, 0, 0).single();
        let Some(end) = end else {
            panic!("valid time");
        };
        let alerts = Alerts::new(config());
        *alerts.slot() = Some(Mute {
            scope: MuteScope::All,
            end: MuteEnd::At(end),
        });
        assert!(!alerts.expire_at(end - chrono::Duration::seconds(1)));
        assert!(alerts.slot().is_some());
        assert!(alerts.expire_at(end));
        assert!(alerts.slot().is_none());
        assert!(!alerts.expire_at(end + chrono::Duration::seconds(1)));
    }
}
