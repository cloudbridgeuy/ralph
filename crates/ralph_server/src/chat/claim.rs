use crate::chat::cut_off;
use crate::cursor_owner::own_instance;
use crate::private_file::check_path;
use crate::warn::warn_if_err;
use ralph_core::chat_memory::{holder_pid, next_lease};
use ralph_core::serve_event_log::ServeId;
use ralph_core::serve_hold_seat::HoldId;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::num::NonZeroU64;
use std::path::Path;

const CHAT_FILE: &str = "CHAT";

#[derive(Debug)]
pub struct ChatClaim {
    pub(super) file: File,
    generation: u64,
}

pub fn fresh_seed() -> Result<u64, getrandom::Error> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
}

pub fn fresh_serve_id(generation: u64) -> Result<ServeId, getrandom::Error> {
    fresh_seed().map(|nonce| ServeId::new(generation, nonce))
}

pub fn fresh_hold_id() -> Result<HoldId, getrandom::Error> {
    fresh_seed().map(|nonce| HoldId(NonZeroU64::new(nonce).unwrap_or(NonZeroU64::MIN)))
}

pub fn is_claimed(dir: &Path) -> bool {
    let path = dir.join(CHAT_FILE);
    if check_path(&path).is_err() {
        return false;
    }
    OpenOptions::new()
        .read(true)
        .open(path)
        .is_ok_and(|file| matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

pub(super) fn claim_chat(dir: &Path) -> io::Result<Result<ChatClaim, Option<u32>>> {
    fs::create_dir_all(dir)?;
    claim_existing_chat(dir)
}

pub(super) fn claim_existing_chat(dir: &Path) -> io::Result<Result<ChatClaim, Option<u32>>> {
    let path = dir.join(CHAT_FILE);
    check_path(&path)?;
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    let locked = file.try_lock();
    if let Err(TryLockError::Error(e)) = locked {
        return Err(e);
    }
    let mut previous = String::new();
    file.read_to_string(&mut previous)?;
    if locked.is_err() {
        return Ok(Err(holder_pid(&previous)));
    }
    let pid = std::process::id();
    let holder = own_instance().map(str::to_string);
    let lease = next_lease(&previous, pid, holder);
    file.set_len(0)?;
    file.seek(SeekFrom::Start(0))?;
    write!(file, "{}", lease.render())?;
    crate::history_log::clear_turn(dir);
    warn_if_err(cut_off::settle(dir), "Failed to record a cut-off chat turn");
    Ok(Ok(ChatClaim {
        file,
        generation: lease.generation,
    }))
}

impl ChatClaim {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn discard(self, dir: &Path) {
        let _ = fs::remove_file(dir.join(CHAT_FILE));
        let _ = fs::remove_dir(dir);
    }
}

impl Drop for ChatClaim {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

#[cfg(test)]
mod tests {
    use crate::chat::memory::Store;
    use ralph_core::chat_cut_off::NOTE;
    use ralph_core::chat_local::notice_record;
    use ralph_core::chat_memory::{Role, Trigger};
    use std::fs;

    fn claimed_log(prepare: impl FnOnce(&Store)) -> Vec<(Role, String)> {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        prepare(&store);
        drop(store.claim_chat().unwrap().unwrap());
        let (entries, _) = store.load_log_quiet().unwrap();
        entries.into_iter().map(|e| (e.role, e.text)).collect()
    }

    #[test]
    fn a_claim_after_an_old_marker_logs_only_the_note() {
        for trigger in [Trigger::User, Trigger::SendIt, Trigger::Worker] {
            let log = claimed_log(|store| store.set_pending_turn(trigger).unwrap());
            assert_eq!(log, [(Role::User, notice_record(NOTE))], "{trigger:?}");
        }
    }

    #[test]
    fn a_claim_after_a_torn_turn_file_logs_only_the_note() {
        let log = claimed_log(|store| {
            store.set_pending_turn(Trigger::User).unwrap();
            fs::write(store.dir().join("turn.json"), r#"{"lines":["h"#).unwrap();
        });
        assert_eq!(log, [(Role::User, notice_record(NOTE))]);
    }

    #[test]
    fn a_claim_after_a_crash_logs_the_line() {
        let log = claimed_log(|store| {
            store.set_pending_turn(Trigger::User).unwrap();
            fs::write(
                store.dir().join("turn.json"),
                r#"{"lines":["hi"],"log_len":0}"#,
            )
            .unwrap();
        });
        assert_eq!(
            log,
            [
                (Role::User, "hi".to_string()),
                (Role::User, notice_record(NOTE))
            ]
        );
    }

    #[test]
    fn a_claim_removes_a_leftover_marker() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        store.set_pending_turn(Trigger::User).unwrap();
        fs::write(dir.path().join("turn.json"), "{}").unwrap();
        drop(store.claim_chat().unwrap().unwrap());
        assert_eq!(store.pending_turn().unwrap(), None);
        assert!(!dir.path().join("turn.json").exists());
    }

    #[test]
    fn a_refused_claim_leaves_the_running_turn_alone() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let _held = store.claim_chat().unwrap().unwrap();
        store.set_pending_turn(Trigger::User).unwrap();
        assert!(store.claim_chat().unwrap().is_err());
        assert_eq!(store.pending_turn().unwrap(), Some(Trigger::User));
        assert_eq!(store.log_len().unwrap(), 0);
    }

    #[test]
    fn a_claim_of_an_existing_chat_creates_no_directory() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("gone");
        let error = Store::new(dir.clone()).claim_existing_chat().map(|_| ());
        assert_eq!(
            error.map_err(|e| e.kind()),
            Err(std::io::ErrorKind::NotFound)
        );
        assert!(!dir.exists());
    }

    #[test]
    fn a_discarded_claim_removes_only_an_empty_directory() {
        let root = tempfile::tempdir().unwrap();
        for (name, kept) in [("empty", false), ("full", true)] {
            let dir = root.path().join(name);
            let claim = Store::new(dir.clone()).claim_chat().unwrap().unwrap();
            if kept {
                fs::write(dir.join("log.jsonl"), "").unwrap();
            }
            claim.discard(&dir);
            assert_eq!(dir.exists(), kept, "{name}");
        }
    }

    #[test]
    fn a_claim_releases_even_while_a_spawned_child_holds_its_fd() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let claim = store.claim_chat().unwrap().unwrap();
        let child_copy = claim.file.try_clone().unwrap();
        drop(claim);
        assert!(store.claim_chat().unwrap().is_ok());
        drop(child_copy);
    }

    #[test]
    fn each_claim_exposes_its_incremented_generation_and_fresh_serve_id_uses_random_nonce() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let first = store.claim_chat().unwrap().unwrap();
        assert_eq!(first.generation(), 1);
        drop(first);
        let second = store.claim_chat().unwrap().unwrap();
        assert_eq!(second.generation(), 2);
        let id_a = super::fresh_serve_id(second.generation()).unwrap();
        let id_b = super::fresh_serve_id(second.generation()).unwrap();
        assert_eq!(id_a.generation, 2);
        assert_ne!(id_a, id_b);
    }

    #[test]
    fn is_claimed_detects_lock_without_creating_chat_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        assert!(!super::is_claimed(path));
        assert!(!path.join(super::CHAT_FILE).exists());
        let store = Store::new(path.to_path_buf());
        let held = store.claim_chat().unwrap().unwrap();
        assert!(super::is_claimed(path));
        drop(held);
        assert!(!super::is_claimed(path));
    }
}
