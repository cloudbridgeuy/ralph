use super::{label_in, thread_dir, write_meta};
use ralph_core::chat_thread::{
    next_count, Accepts, FindError, ThreadId, ThreadLabel, ThreadMeta, ThreadRef, THREADS_DIR,
};
use ralph_core::chat_thread_log::{parse_tombstones, DROPPED_FILE};
use ralph_server::chat::memory::Store;
use ralph_server::chat::thread::find;
use ralph_server::private_file::check_path;
use std::fs;
use std::io;
use std::path::Path;

pub const NEXT_ID_FILE: &str = "next-id";

pub fn open_or_create(main: &Path, typed: &ThreadRef, new: bool) -> Result<ThreadId, String> {
    if !new {
        match find(main, typed, Accepts::OPEN) {
            Ok(id) => return Ok(id),
            Err(FindError::Unknown(_)) => refuse_parked(main, typed)?,
            Err(e) => return Err(e.to_string()),
        }
    }
    let failed = |e: io::Error| format!("could not open thread {typed}: {e}");
    let meta = ThreadMeta {
        name: None,
        base: Store::new(main.to_path_buf()).log_len().map_err(failed)?,
        created: chrono::Utc::now().to_rfc3339(),
        merged: None,
        parked: None,
        auto: None,
        model: None,
        closed: false,
        refused: None,
    };
    create(main, &typed.to_label(), meta).map_err(failed)
}

fn refuse_parked(main: &Path, typed: &ThreadRef) -> Result<(), String> {
    match find(main, typed, Accepts::PARKED) {
        Ok(id) => Err(parked_refusal(&label_in(&thread_dir(main, &id), &id), &id)),
        Err(FindError::Unknown(_)) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

pub(super) fn parked_refusal(label: &ThreadLabel, id: &ThreadId) -> String {
    format!(
        "thread {label} is parked; `ralph thread revive {id}` opens it again. In main's chat, /thread revive {id} does it."
    )
}

pub fn create(main: &Path, label: &ThreadLabel, mut meta: ThreadMeta) -> io::Result<ThreadId> {
    let threads = main.join(THREADS_DIR);
    fs::create_dir_all(&threads)?;
    let mut n = next_count(read_counter(&threads), &taken_ids(&threads));
    let (id, dir) = loop {
        let candidate = ThreadId::counted(n);
        let dir = thread_dir(main, &candidate);
        match fs::create_dir(&dir) {
            Ok(()) => break (candidate, dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n = n.saturating_add(1),
            Err(e) => return Err(e),
        }
    };
    meta.name = Some(label.clone());
    if let Err(e) = write_meta(&dir, &meta).and_then(|()| write_counter(&threads, n + 1)) {
        let _ = fs::remove_dir_all(&dir);
        return Err(e);
    }
    Ok(id)
}

fn read_counter(threads: &Path) -> Option<u64> {
    fs::read_to_string(threads.join(NEXT_ID_FILE))
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
}

fn write_counter(threads: &Path, next: u64) -> io::Result<()> {
    let target = threads.join(NEXT_ID_FILE);
    check_path(&target)?;
    let tmp = threads.join(format!("{NEXT_ID_FILE}.{}.tmp", std::process::id()));
    check_path(&tmp)?;
    if let Err(e) = fs::write(&tmp, format!("{next}\n")).and_then(|()| fs::rename(&tmp, &target)) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

fn taken_ids(threads: &Path) -> Vec<ThreadId> {
    let mut taken: Vec<ThreadId> = fs::read_dir(threads)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|entry| ThreadId::parse(entry.ok()?.file_name().to_str()?).ok())
        .collect();
    if let Ok(text) = fs::read_to_string(threads.join(DROPPED_FILE)) {
        taken.extend(parse_tombstones(&text).into_iter().map(|t| t.name));
    }
    taken
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::thread::{drop_thread, ensure, read_meta, thread_dir};
    use ralph_core::chat_thread::{
        Accepts, ThreadId, ThreadLabel, ThreadMeta, ThreadRef, THREADS_DIR, THREAD_FILE,
    };
    use ralph_server::chat::thread::find;
    use std::fs;

    fn label(s: &str) -> ThreadLabel {
        ThreadLabel::parse(s).unwrap()
    }

    fn meta() -> ThreadMeta {
        ThreadMeta {
            name: None,
            base: 2,
            created: "2026-01-01T00:00:00Z".to_string(),
            merged: None,
            parked: None,
            auto: None,
            model: None,
            closed: false,
            refused: None,
        }
    }

    #[test]
    fn open_new_name_allocates_t1() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let id = create(&main, &label("auth fix"), meta()).unwrap();
        assert_eq!(id.as_str(), "t1");
        let stored = read_meta(&thread_dir(&main, &id)).unwrap();
        assert_eq!(stored.label(&id).as_str(), "auth fix");
        assert_eq!(
            find(&main, &ThreadRef::parse("auth fix").unwrap(), Accepts::OPEN),
            Ok(id)
        );
    }

    #[test]
    fn allocation_skips_a_legacy_t1_folder() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        ensure(&main, &ThreadId::parse("t1").unwrap()).unwrap();
        let id = create(&main, &label("auth fix"), meta()).unwrap();
        assert_eq!(id.as_str(), "t2");
    }

    #[test]
    fn dropped_id_is_never_reused() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let t1 = create(&main, &label("first"), meta()).unwrap();
        assert_eq!(t1.as_str(), "t1");
        drop_thread(&main, &t1, Vec::new).unwrap();
        let t2 = create(&main, &label("second"), meta()).unwrap();
        assert_eq!(t2.as_str(), "t2");
    }

    #[test]
    fn folder_without_counter_is_not_reused() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let t1 = create(&main, &label("first"), meta()).unwrap();
        assert_eq!(t1.as_str(), "t1");
        fs::remove_file(main.join(THREADS_DIR).join(NEXT_ID_FILE)).unwrap();
        let t2 = create(&main, &label("second"), meta()).unwrap();
        assert_eq!(t2.as_str(), "t2");
    }

    #[test]
    fn open_new_flag_makes_a_second_thread_with_a_live_name() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let name = ThreadRef::parse("auth fix").unwrap();
        let t1 = open_or_create(&main, &name, false).unwrap();
        let t2 = open_or_create(&main, &name, true).unwrap();
        assert_eq!((t1.as_str(), t2.as_str()), ("t1", "t2"));
        assert!(open_or_create(&main, &name, false).is_err());
    }

    #[test]
    fn a_parked_name_refuses_instead_of_making_a_second_thread() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let name = ThreadRef::parse("auth fix").unwrap();
        let park = |id: &ThreadId| {
            let dir = thread_dir(&main, id);
            let mut stored = read_meta(&dir).unwrap();
            stored.parked = Some(ralph_core::chat_thread::Parked {
                at: "2026-01-02T00:00:00Z".to_string(),
            });
            write_meta(&dir, &stored).unwrap();
        };
        let open = || open_or_create(&main, &name, false).map(|id| id.as_str().to_string());
        park(&open_or_create(&main, &name, false).unwrap());
        assert_eq!(
            open(),
            Err("thread auth fix is parked; `ralph thread revive t1` opens it again. In main's chat, /thread revive t1 does it.".to_string())
        );
        park(&open_or_create(&main, &name, true).unwrap());
        assert_eq!(
            open(),
            Err("2 threads are named 'auth fix': t1, t2. Use the id.".to_string())
        );
    }

    #[test]
    fn merged_name_opens_a_new_thread() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let name = ThreadRef::parse("auth fix").unwrap();
        let t1 = open_or_create(&main, &name, false).unwrap();
        let dir = thread_dir(&main, &t1);
        let mut stored = read_meta(&dir).unwrap();
        stored.merged = Some(ralph_core::chat_thread::Merged {
            at: "2026-01-02T00:00:00Z".to_string(),
            digest: "done".to_string(),
            landed: None,
        });
        write_meta(&dir, &stored).unwrap();
        let t2 = open_or_create(&main, &name, false).unwrap();
        assert_eq!(t2.as_str(), "t2");
    }

    #[test]
    fn read_meta_with_invalid_name_falls_back_to_id() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let id = ThreadId::parse("t5").unwrap();
        let dir = thread_dir(&main, &id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(THREAD_FILE),
            r#"{"name":"bad\u001b[31m","base":1,"created":"2026-01-01T00:00:00Z"}"#,
        )
        .unwrap();
        let loaded = read_meta(&dir).unwrap();
        assert_eq!(loaded.name, None);
        assert_eq!(loaded.label(&id).as_str(), "t5");
    }
}
