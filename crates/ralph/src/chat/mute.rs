use chrono::{DateTime, Local, Utc};
use ralph_core::chat_mute::{
    apply, effective, encode, lapsed, marker, mute_path, persist, restore, Mute, MuteCommand,
    MuteMarker, Persist, Restored,
};
use ralph_core::inbox_alert::AlertConfig;
use ralph_server::cursor_owner::write_file_atomic;
use ralph_server::warn::warn;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[derive(Default)]
struct Slot {
    mute: Option<Mute>,
    file: Option<PathBuf>,
}

#[derive(Clone)]
pub(crate) struct Alerts {
    base: AlertConfig,
    slot: Arc<Mutex<Slot>>,
}

impl Alerts {
    pub(crate) fn new(base: AlertConfig) -> Self {
        Self {
            base,
            slot: Arc::default(),
        }
    }

    pub(crate) fn stored(base: AlertConfig, store: &Path) -> Self {
        let alerts = Self::new(base);
        alerts.attach(store);
        alerts
    }

    pub(crate) fn attach(&self, store: &Path) {
        let file = mute_path(store);
        let mut slot = self.slot();
        slot.mute = load_mute(&file, Utc::now());
        slot.file = Some(file);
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

    fn slot(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn current(&self) -> AlertConfig {
        effective(&self.base, self.slot().mute, Utc::now())
    }

    pub(crate) fn run(&self, command: MuteCommand) -> String {
        let mut slot = self.slot();
        let before = slot.mute;
        let applied = apply(command, &self.base, before, Utc::now(), &Local);
        slot.mute = applied.mute;
        let saved = slot.file.as_deref().map_or(Ok(()), |file| {
            save_mute(file, persist(before, applied.mute))
        });
        match saved {
            Ok(()) => applied.reply,
            Err(error) => format!("{}\nNot saved: {error}.", applied.reply),
        }
    }

    pub(crate) fn marker(&self) -> Option<MuteMarker> {
        marker(self.slot().mute, Utc::now(), &Local)
    }

    pub(crate) fn expire(&self) -> bool {
        self.expire_at(Utc::now())
    }

    fn expire_at(&self, now: DateTime<Utc>) -> bool {
        let mut slot = self.slot();
        let ended = lapsed(slot.mute, now);
        if ended {
            slot.mute = slot.file.as_deref().and_then(|file| load_mute(file, now));
        }
        ended
    }
}

fn load_mute(file: &Path, now: DateTime<Utc>) -> Option<Mute> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => {
            warn(format!("Could not read {}: {error}", file.display()));
            return None;
        }
    };
    match restore(&text, now) {
        Restored::Live(mute) => return Some(mute),
        Restored::Lapsed => {}
        Restored::Unreadable(error) => {
            warn(format!("Ignored the mute in {}: {error}", file.display()));
        }
    }
    if let Err(error) = save_mute(file, Persist::Remove) {
        warn(format!("Could not remove {}: {error}", file.display()));
    }
    None
}

fn save_mute(file: &Path, action: Persist) -> io::Result<()> {
    match action {
        Persist::Keep => Ok(()),
        Persist::Write(mute) => write_file_atomic(file, &encode(mute)),
        Persist::Remove => match std::fs::remove_file(file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            done => done,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use ralph_core::chat_mute::{encode, mute_path, parse_mute_args, MuteEnd, MuteScope};
    use std::path::Path;
    use tempfile::TempDir;

    fn config() -> AlertConfig {
        AlertConfig {
            sound: true,
            notification: true,
            unknown_focus: Default::default(),
            terminal_status: None,
        }
    }

    fn end() -> DateTime<Utc> {
        let end = Utc.with_ymd_and_hms(2026, 12, 12, 14, 0, 0).single();
        let Some(end) = end else {
            panic!("valid time");
        };
        end
    }

    fn timed() -> Mute {
        Mute {
            scope: MuteScope::All,
            end: MuteEnd::At(end()),
        }
    }

    fn open() -> Mute {
        Mute {
            scope: MuteScope::Sound,
            end: MuteEnd::Never,
        }
    }

    fn store() -> TempDir {
        TempDir::new().unwrap()
    }

    fn write(store: &Path, text: &str) {
        std::fs::write(mute_path(store), text).unwrap();
    }

    #[test]
    fn expire_reports_a_lapsed_mute_once() {
        let alerts = Alerts::new(config());
        alerts.slot().mute = Some(timed());
        assert!(!alerts.expire_at(end() - chrono::Duration::seconds(1)));
        assert!(alerts.slot().mute.is_some());
        assert!(alerts.expire_at(end()));
        assert!(alerts.slot().mute.is_none());
        assert!(!alerts.expire_at(end() + chrono::Duration::seconds(1)));
    }

    #[test]
    fn a_store_without_a_file_starts_unmuted() {
        let dir = store();
        let alerts = Alerts::stored(config(), dir.path());
        assert!(alerts.marker().is_none());
        assert!(!mute_path(dir.path()).exists());
    }

    #[test]
    fn stored_alerts_restore_a_live_mute() {
        let dir = store();
        write(dir.path(), &encode(open()));
        let alerts = Alerts::stored(config(), dir.path());
        assert_eq!(alerts.slot().mute, Some(open()));
        assert!(!alerts.current().sound);
    }

    #[test]
    fn stored_alerts_remove_a_lapsed_file() {
        let dir = store();
        let lapsed = Mute {
            end: MuteEnd::At(Utc.timestamp_opt(0, 0).unwrap()),
            ..timed()
        };
        write(dir.path(), &encode(lapsed));
        let alerts = Alerts::stored(config(), dir.path());
        assert!(alerts.slot().mute.is_none());
        assert!(!mute_path(dir.path()).exists());
    }

    #[test]
    fn stored_alerts_remove_an_unreadable_file() {
        let dir = store();
        write(dir.path(), "{\"scope\":\"loud\"}");
        let alerts = Alerts::stored(config(), dir.path());
        assert!(alerts.slot().mute.is_none());
        assert!(!mute_path(dir.path()).exists());
    }

    #[test]
    fn mute_then_unmute_writes_then_removes_the_file() {
        let dir = store();
        let alerts = Alerts::stored(config(), dir.path());
        alerts.run(parse_mute_args("sound"));
        let text = std::fs::read_to_string(mute_path(dir.path())).unwrap();
        assert_eq!(text, encode(open()));
        alerts.run(MuteCommand::Stop);
        assert!(!mute_path(dir.path()).exists());
    }

    #[test]
    fn a_thread_store_writes_the_root_file() {
        let dir = store();
        let thread = dir.path().join("threads").join("t3");
        let alerts = Alerts::stored(config(), &thread);
        alerts.run(parse_mute_args(""));
        assert!(dir.path().join("mute.json").exists());
    }

    #[test]
    fn expiry_removes_the_file_only_when_it_still_holds_a_lapsed_mute() {
        let dir = store();
        let alerts = Alerts::stored(config(), dir.path());
        alerts.slot().mute = Some(timed());
        write(dir.path(), &encode(timed()));
        assert!(alerts.expire_at(end()));
        assert!(!mute_path(dir.path()).exists());

        alerts.slot().mute = Some(timed());
        write(dir.path(), &encode(open()));
        assert!(alerts.expire_at(end()));
        assert!(mute_path(dir.path()).exists());
        assert_eq!(alerts.slot().mute, Some(open()));
    }

    #[test]
    fn clones_made_before_attach_share_the_persisted_state() {
        let dir = store();
        write(dir.path(), &encode(open()));
        let alerts = Alerts::new(config());
        let early = alerts.clone();
        alerts.attach(dir.path());
        assert_eq!(early.slot().mute, Some(open()));
        early.run(MuteCommand::Stop);
        assert!(!mute_path(dir.path()).exists());
        assert!(alerts.marker().is_none());
    }
}
