use chrono::{DateTime, Local, Utc};
use ralph_core::chat_mute::{
    apply, decide, effective, encode, format_outcome, live, marker, mute_path, persist, restore,
    Mute, MuteAction, MuteCommand, MuteError, MuteMarker, MuteOutcome, MuteSurface, Persist,
    Restored,
};
use ralph_core::inbox_alert::AlertConfig;
use ralph_server::config::ChatSection;
use ralph_server::cursor_owner::write_file_atomic;
use ralph_server::warn::warn;
use std::fmt;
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
    prints_inbox: bool,
}

impl Alerts {
    pub(crate) fn new(base: AlertConfig) -> Self {
        Self {
            base,
            slot: Arc::default(),
            prints_inbox: true,
        }
    }

    pub(crate) fn without_inbox_text(mut self) -> Self {
        self.prints_inbox = false;
        self
    }

    pub(crate) fn prints_inbox(&self) -> bool {
        self.prints_inbox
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
        let now = Utc::now();
        let before = latest(&slot, now);
        let applied = apply(command, &self.base, before, now, &Local);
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

    pub(crate) fn sync(&self) -> bool {
        self.sync_at(Utc::now())
    }

    pub(crate) fn sync_remote(&self, mute: Option<Mute>) -> bool {
        let mut slot = self.slot();
        let next = live(mute, Utc::now());
        let changed = slot.mute != next;
        slot.mute = next;
        changed
    }

    pub(crate) fn format_remote_reply(&self, outcome: &MuteOutcome) -> String {
        format_outcome(outcome, &self.base, MuteSurface::Chat, Utc::now(), &Local)
    }

    fn sync_at(&self, now: DateTime<Utc>) -> bool {
        let mut slot = self.slot();
        let next = latest(&slot, now);
        let changed = slot.mute != next;
        slot.mute = next;
        changed
    }
}

#[derive(Debug)]
pub(crate) enum MuteRunError {
    Domain(MuteError),
    Save { path: PathBuf, source: io::Error },
}

impl fmt::Display for MuteRunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Domain(error) => error.fmt(f),
            Self::Save { path, source } => {
                write!(f, "Could not save {}: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for MuteRunError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Domain(error) => Some(error),
            Self::Save { source, .. } => Some(source),
        }
    }
}

pub(crate) fn configured_alerts(chat: &ChatSection) -> AlertConfig {
    AlertConfig {
        sound: chat.inbox_alert_sound,
        notification: chat.inbox_alert_notification,
        unknown_focus: chat.inbox_alert_unknown_focus,
        terminal_status: None,
    }
}

pub(crate) fn run_once(store: &Path, action: MuteAction) -> Result<MuteOutcome, MuteRunError> {
    let now = Utc::now();
    let path = mute_path(store);
    let before = read_mute(&path, now);
    let decision = decide(action, before, now, &Local).map_err(MuteRunError::Domain)?;
    save_mute(&path, persist(before, decision.mute))
        .map_err(|source| MuteRunError::Save { path, source })?;
    Ok(decision.outcome)
}

fn latest(slot: &Slot, now: DateTime<Utc>) -> Option<Mute> {
    match slot.file.as_deref() {
        Some(file) => read_mute(file, now),
        None => live(slot.mute, now),
    }
}

fn restored(file: &Path, now: DateTime<Utc>) -> io::Result<Option<Restored>> {
    match std::fs::read_to_string(file) {
        Ok(text) => Ok(Some(restore(&text, now))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn read_mute(file: &Path, now: DateTime<Utc>) -> Option<Mute> {
    match restored(file, now) {
        Ok(Some(Restored::Live(mute))) => Some(mute),
        _ => None,
    }
}

fn load_mute(file: &Path, now: DateTime<Utc>) -> Option<Mute> {
    let restored = match restored(file, now) {
        Ok(Some(restored)) => restored,
        Ok(None) => return None,
        Err(error) => {
            warn(format!("Could not read {}: {error}", file.display()));
            return None;
        }
    };
    match restored {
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

pub(crate) fn write_root_mute(
    store: &Path,
    before: Option<Mute>,
    after: Option<Mute>,
) -> io::Result<()> {
    save_mute(&mute_path(store), persist(before, after))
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
    use ralph_core::chat_mute::{
        encode, mute_path, parse_mute_args, MuteAction, MuteEnd, MuteError, MuteOutcome, MuteScope,
        MuteSpan,
    };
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

    fn ancient() -> Mute {
        Mute {
            end: MuteEnd::At(Utc.timestamp_opt(0, 0).unwrap()),
            ..timed()
        }
    }

    #[test]
    fn unattached_alerts_still_lapse_in_memory() {
        let alerts = Alerts::new(config());
        alerts.slot().mute = Some(timed());
        assert!(!alerts.sync_at(end() - chrono::Duration::seconds(1)));
        assert!(alerts.slot().mute.is_some());
        assert!(alerts.sync_at(end()));
        assert!(alerts.slot().mute.is_none());
        assert!(!alerts.sync_at(end() + chrono::Duration::seconds(1)));
    }

    #[test]
    fn sync_picks_up_an_external_write() {
        let dir = store();
        let alerts = Alerts::stored(config(), dir.path());
        write(dir.path(), &encode(open()));
        assert!(alerts.sync_at(end()));
        assert_eq!(alerts.slot().mute, Some(open()));
        assert!(!alerts.current().sound);
        assert!(alerts.marker().is_some());
        assert!(!alerts.sync_at(end()));
    }

    #[test]
    fn sync_picks_up_an_external_removal() {
        let dir = store();
        write(dir.path(), &encode(open()));
        let alerts = Alerts::stored(config(), dir.path());
        std::fs::remove_file(mute_path(dir.path())).unwrap();
        assert!(alerts.sync_at(end()));
        assert!(alerts.marker().is_none());
        assert!(alerts.current().sound);
    }

    #[test]
    fn sync_never_deletes_a_lapsed_or_unreadable_file() {
        let dir = store();
        let alerts = Alerts::stored(config(), dir.path());
        alerts.slot().mute = Some(timed());
        write(dir.path(), &encode(timed()));
        assert!(alerts.sync_at(end()));
        assert!(alerts.slot().mute.is_none());
        assert!(mute_path(dir.path()).exists());

        write(dir.path(), "{");
        assert!(!alerts.sync_at(end()));
        assert!(mute_path(dir.path()).exists());
    }

    #[test]
    fn status_after_a_lapse_keeps_a_newer_external_file() {
        let dir = store();
        let alerts = Alerts::stored(config(), dir.path());
        alerts.slot().mute = Some(ancient());
        write(dir.path(), &encode(open()));
        let reply = alerts.run(MuteCommand::Status);
        assert!(reply.starts_with("Sound muted"), "{reply}");
        let text = std::fs::read_to_string(mute_path(dir.path())).unwrap();
        assert_eq!(text, encode(open()));
    }

    #[test]
    fn status_reads_the_file_not_memory() {
        let dir = store();
        let alerts = Alerts::stored(config(), dir.path());
        write(dir.path(), &encode(open()));
        let reply = alerts.run(MuteCommand::Status);
        assert!(reply.starts_with("Sound muted"), "{reply}");
    }

    #[test]
    fn unmute_removes_an_external_mute() {
        let dir = store();
        let alerts = Alerts::stored(config(), dir.path());
        write(dir.path(), &encode(open()));
        assert_eq!(alerts.run(MuteCommand::Stop), "Unmuted.");
        assert!(!mute_path(dir.path()).exists());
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
        write(dir.path(), &encode(ancient()));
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

    fn sound_mute() -> MuteAction {
        MuteAction::Start {
            scope: MuteScope::Sound,
            span: MuteSpan::Open,
        }
    }

    #[test]
    fn run_once_writes_then_removes_the_root_file() {
        let dir = store();
        let thread = dir.path().join("threads").join("t3");
        let started = run_once(&thread, sound_mute()).unwrap();
        assert_eq!(started, MuteOutcome::Started(open()));
        let text = std::fs::read_to_string(mute_path(dir.path())).unwrap();
        assert_eq!(text, encode(open()));
        assert_eq!(
            run_once(&thread, MuteAction::Status).unwrap(),
            MuteOutcome::Status(Some(open()))
        );
        assert_eq!(
            run_once(&thread, MuteAction::Stop).unwrap(),
            MuteOutcome::Unmuted
        );
        assert!(!mute_path(dir.path()).exists());
    }

    #[test]
    fn run_once_reports_a_save_failure_as_save() {
        let dir = store();
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, "").unwrap();
        let error = run_once(&blocker, sound_mute()).unwrap_err();
        assert!(
            matches!(&error, MuteRunError::Save { path, .. } if *path == mute_path(&blocker)),
            "{error}"
        );
    }

    #[test]
    fn run_once_reports_a_huge_duration_as_domain() {
        let dir = store();
        let huge = MuteAction::Start {
            scope: MuteScope::All,
            span: MuteSpan::For(std::time::Duration::from_secs(u64::MAX)),
        };
        let error = run_once(dir.path(), huge).unwrap_err();
        assert!(matches!(error, MuteRunError::Domain(MuteError::TooLong)));
        assert!(!mute_path(dir.path()).exists());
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

    #[test]
    fn local_chat_mute_file_sync_unchanged() {
        let dir = store();
        let alerts = Alerts::stored(config(), dir.path());
        alerts.run(parse_mute_args("30m"));
        assert!(mute_path(dir.path()).exists());
        assert!(alerts.marker().is_some());
        assert!(!alerts.sync());
        assert!(alerts.marker().is_some());
        alerts.run(MuteCommand::Stop);
        assert!(!mute_path(dir.path()).exists());
        assert!(alerts.marker().is_none());
    }
}
