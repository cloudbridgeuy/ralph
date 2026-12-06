use crate::chat::cut_off;
use crate::cursor_owner::own_instance;
use crate::private_file::check_path;
use crate::warn::warn_if_err;
use ralph_core::chat_memory::{holder_pid, next_lease};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

#[derive(Debug)]
pub struct ChatClaim(pub(super) File);

pub(super) fn claim_chat(dir: &Path) -> io::Result<Result<ChatClaim, Option<u32>>> {
    fs::create_dir_all(dir)?;
    let path = dir.join("CHAT");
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
    file.set_len(0)?;
    file.seek(SeekFrom::Start(0))?;
    write!(file, "{}", next_lease(&previous, pid, holder).render())?;
    crate::history_log::clear_turn(dir);
    warn_if_err(cut_off::settle(dir), "Failed to record a cut-off chat turn");
    Ok(Ok(ChatClaim(file)))
}

impl Drop for ChatClaim {
    fn drop(&mut self) {
        let _ = self.0.unlock();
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
    fn a_claim_releases_even_while_a_spawned_child_holds_its_fd() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let claim = store.claim_chat().unwrap().unwrap();
        let child_copy = claim.0.try_clone().unwrap();
        drop(claim);
        assert!(store.claim_chat().unwrap().is_ok());
        drop(child_copy);
    }
}
