use ralph_core::chat_thread::{ThreadId, ThreadMeta, THREADS_DIR};
use ralph_core::chat_thread_log::{tombstone_line, DROPPED_FILE};
use ralph_server::private_file::check_path;
use ralph_server::warn::warn_if_err;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

pub(super) fn record_drop(main: &Path, name: &ThreadId, meta: &ThreadMeta) {
    let line = tombstone_line(name, meta, &chrono::Utc::now().to_rfc3339());
    warn_if_err(append(main, &line), drop_record_failure(name, meta));
}

fn drop_record_failure(name: &ThreadId, meta: &ThreadMeta) -> String {
    format!("Failed to record the dropped thread {}", meta.label(name))
}

fn append(main: &Path, line: &str) -> io::Result<()> {
    let dir = main.join(THREADS_DIR);
    fs::create_dir_all(&dir)?;
    let path = dir.join(DROPPED_FILE);
    check_path(&path)?;
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(path)?;
    let prefix = separator(last_byte(&mut file)?);
    file.write_all(format!("{prefix}{line}").as_bytes())
}

fn separator(last: Option<u8>) -> &'static str {
    match last {
        Some(byte) if byte != b'\n' => "\n",
        _ => "",
    }
}

fn last_byte(file: &mut File) -> io::Result<Option<u8>> {
    if file.metadata()?.len() == 0 {
        return Ok(None);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut byte = [0u8];
    file.read_exact(&mut byte)?;
    Ok(Some(byte[0]))
}

#[cfg(test)]
mod tests {
    use super::{drop_record_failure, separator};
    use crate::chat::thread::{drop_thread, ensure, read_meta, rows, thread_dir, write_meta};
    use ralph_core::chat_status::Listed;
    use ralph_core::chat_thread::{
        DropRefused, Merged, ThreadId, ThreadMeta, THREADS_DIR, THREAD_FILE,
    };
    use ralph_core::chat_thread_log::{parse_tombstones, DROPPED_FILE};
    use ralph_core::worker::{HarnessId, WorkerId};
    use ralph_server::chat::memory::Store;
    use std::path::Path;

    fn name(s: &str) -> ThreadId {
        ThreadId::parse(s).unwrap()
    }

    fn dropped(main: &Path) -> String {
        std::fs::read_to_string(main.join(THREADS_DIR).join(DROPPED_FILE)).unwrap_or_default()
    }

    #[test]
    fn a_drop_deletes_the_folder_and_leaves_one_tombstone() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let meta = ensure(&main, &name("auth")).unwrap();
        drop_thread(&main, &name("auth"), Vec::new).unwrap();
        assert!(!thread_dir(&main, &name("auth")).exists());
        let text = dropped(&main);
        assert_eq!(text.lines().count(), 1);
        let tombstones = parse_tombstones(&text);
        assert_eq!(tombstones[0].name.as_str(), "auth");
        assert_eq!(tombstones[0].base, meta.base);
        assert_eq!(tombstones[0].created, meta.created);
    }

    #[test]
    fn later_drops_append_in_order() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        for thread in ["one", "two"] {
            ensure(&main, &name(thread)).unwrap();
            drop_thread(&main, &name(thread), Vec::new).unwrap();
        }
        let names: Vec<_> = parse_tombstones(&dropped(&main))
            .into_iter()
            .map(|t| t.name.to_string())
            .collect();
        assert_eq!(names, vec!["one", "two"]);
    }

    #[test]
    fn the_tombstone_file_is_not_a_thread() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        ensure(&main, &name("keep")).unwrap();
        ensure(&main, &name("gone")).unwrap();
        drop_thread(&main, &name("gone"), Vec::new).unwrap();
        let listed = rows(&main, &crate::chat::thread::ListProbe::idle(&|_| 0)).unwrap();
        let names: Vec<&str> = listed.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, vec!["keep"]);
        let open: Vec<String> = ralph_server::chat::thread::rows(&main)
            .into_iter()
            .map(|r| r.id.to_string())
            .collect();
        assert_eq!(open, vec!["keep"]);
    }

    #[test]
    fn a_refused_drop_writes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        ensure(&main, &name("auth")).unwrap();
        assert!(drop_thread(&main, &name("auth"), || vec![Listed::headless(
            "w1",
            HarnessId::Claude
        )])
        .is_err());
        let held = Store::new(thread_dir(&main, &name("auth")))
            .claim_chat()
            .unwrap()
            .unwrap();
        assert!(drop_thread(&main, &name("auth"), Vec::new).is_err());
        drop(held);
        assert!(!main.join(THREADS_DIR).join(DROPPED_FILE).exists());
        assert!(thread_dir(&main, &name("auth")).exists());
    }

    fn refused_for(main: &Path, ids: &[&str]) -> DropRefused {
        ensure(main, &name("auth")).unwrap();
        let listed = ids.iter().map(|id| Listed::headless(id, HarnessId::Claude));
        drop_thread(main, &name("auth"), || listed.collect()).unwrap_err()
    }

    #[test]
    fn a_drop_refused_for_workers_carries_their_ids() {
        let root = tempfile::tempdir().unwrap();
        let w1 = WorkerId::parse("w1").unwrap();
        assert_eq!(
            refused_for(root.path(), &["w1"]),
            DropRefused::Workers(vec![w1])
        );
    }

    #[test]
    fn a_drop_refused_for_an_unparsed_entry_keeps_its_raw_text() {
        let root = tempfile::tempdir().unwrap();
        let refused = refused_for(root.path(), &["bad_id", "w1"]);
        assert!(
            matches!(
                &refused,
                DropRefused::Unparsed { workers, raw }
                    if workers.len() == 1 && raw.len() == 1 && raw[0].as_str() == "bad_id"
            ),
            "{refused:?}"
        );
        assert_eq!(
            refused.line(&name("auth")),
            "thread auth has workers (bad_id, w1); close them from thread auth's chat first."
        );
    }

    #[test]
    fn a_drop_of_a_held_thread_names_the_holding_pid() {
        let root = tempfile::tempdir().unwrap();
        ensure(root.path(), &name("auth")).unwrap();
        let _held = Store::new(thread_dir(root.path(), &name("auth")))
            .claim_chat()
            .unwrap()
            .unwrap();
        let pid = Some(std::process::id());
        assert_eq!(refused_for(root.path(), &[]), DropRefused::InUse { pid });
    }

    #[test]
    fn a_drop_of_a_missing_thread_names_it() {
        let root = tempfile::tempdir().unwrap();
        let ghost = name("ghost");
        let refused = drop_thread(root.path(), &ghost, Vec::new).unwrap_err();
        assert_eq!(refused, DropRefused::UnknownThread(ghost.clone()));
        assert_eq!(
            refused.line(&ghost),
            "no thread ghost; `ralph thread ls` lists them."
        );
    }

    #[test]
    fn a_drop_of_a_merged_thread_names_it() {
        let root = tempfile::tempdir().unwrap();
        let auth = name("auth");
        let meta = ensure(root.path(), &auth).unwrap();
        let merged = Some(Merged {
            at: meta.created.clone(),
            digest: String::new(),
            landed: None,
        });
        let dir = thread_dir(root.path(), &auth);
        write_meta(&dir, &ThreadMeta { merged, ..meta }).unwrap();
        let refused = drop_thread(root.path(), &auth, Vec::new).unwrap_err();
        assert_eq!(refused, DropRefused::Merged(auth.clone()));
        assert_eq!(
            refused.line(&auth),
            "thread auth is merged into main and stays read-only; `ralph chat --thread auth history` still reads it."
        );
    }

    #[test]
    fn a_drop_of_an_unreadable_thread_record_is_a_read_error() {
        let root = tempfile::tempdir().unwrap();
        let auth = name("auth");
        ensure(root.path(), &auth).unwrap();
        let dir = thread_dir(root.path(), &auth);
        std::fs::write(dir.join(THREAD_FILE), "{").unwrap();
        let text = format!("thread auth: {}", read_meta(&dir).unwrap_err());
        let refused = drop_thread(root.path(), &auth, Vec::new).unwrap_err();
        assert_eq!(refused, DropRefused::Io(text));
    }

    #[test]
    fn a_drop_after_a_torn_last_line_starts_a_new_line() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let threads = main.join(THREADS_DIR);
        std::fs::create_dir_all(&threads).unwrap();
        std::fs::write(threads.join(DROPPED_FILE), "{\"name\":\"old").unwrap();
        ensure(&main, &name("new")).unwrap();
        drop_thread(&main, &name("new"), Vec::new).unwrap();
        let text = dropped(&main);
        assert_eq!(text.lines().count(), 2, "{text}");
        assert_eq!(text.lines().next(), Some("{\"name\":\"old"));
        let names: Vec<_> = parse_tombstones(&text)
            .into_iter()
            .map(|t| t.name.to_string())
            .collect();
        assert_eq!(names, vec!["new"]);
    }

    #[test]
    fn a_failed_drop_record_names_the_label() {
        let root = tempfile::tempdir().unwrap();
        let id = name("t4");
        let label = ralph_core::chat_thread::ThreadLabel::parse("Auth work").unwrap();
        let meta = ThreadMeta {
            name: Some(label),
            ..ensure(root.path(), &id).unwrap()
        };
        assert_eq!(
            drop_record_failure(&id, &meta),
            "Failed to record the dropped thread Auth work"
        );
    }

    #[test]
    fn a_line_break_is_needed_only_after_an_unterminated_line() {
        assert_eq!(separator(None), "");
        assert_eq!(separator(Some(b'\n')), "");
        assert_eq!(separator(Some(b'}')), "\n");
    }

    #[test]
    fn dropping_an_unknown_thread_writes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        assert!(drop_thread(&main, &name("ghost"), Vec::new).is_err());
        assert_eq!(dropped(&main), "");
    }
}
