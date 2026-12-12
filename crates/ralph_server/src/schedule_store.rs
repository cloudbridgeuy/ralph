use crate::warn::{warn, warn_if_err};
use ralph_core::schedule::Task;
use ralph_core::schedule_request::SCHEDULE_DIR;
use ralph_core::watch_store::file_name;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub fn scheduled_tasks(store_dir: &Path) -> Vec<Task> {
    ScheduleStore::new(store_dir.join(SCHEDULE_DIR)).load_all()
}

#[derive(Debug, Clone)]
pub struct ScheduleStore {
    dir: PathBuf,
}

impl ScheduleStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn save(&self, task: &Task) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let name = file_name(&task.id);
        let tmp = self.dir.join(format!(".{name}"));
        fs::write(&tmp, serde_json::to_vec(task)?)?;
        fs::rename(tmp, self.dir.join(name))
    }

    pub fn remove(&self, id: &str) {
        remove_file(&self.dir.join(file_name(id)));
    }

    pub fn load_all(&self) -> Vec<Task> {
        self.record_paths()
            .into_iter()
            .filter_map(|path| load(&path))
            .collect()
    }

    pub fn read_all(&self) -> Vec<Task> {
        if !fs::symlink_metadata(&self.dir).is_ok_and(|meta| meta.is_dir()) {
            return Vec::new();
        }
        let mut paths = self.record_paths();
        paths.sort();
        paths
            .into_iter()
            .filter(|path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()))
            .filter(|path| crate::private_file::check_path(path).is_ok())
            .filter_map(|path| match decode(&path) {
                Ok(task) => Some(task),
                Err(e) => {
                    warn(format!(
                        "skipping unreadable scheduled task {}: {e}",
                        path.display()
                    ));
                    None
                }
            })
            .collect()
    }

    fn record_paths(&self) -> Vec<PathBuf> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Vec::new(),
            Err(e) => {
                warn(format!("reading scheduled tasks: {e}"));
                return Vec::new();
            }
        };
        entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| is_record(path))
            .collect()
    }
}

fn is_record(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "json")
        && path
            .file_name()
            .is_some_and(|name| !name.to_string_lossy().starts_with('.'))
}

fn decode(path: &Path) -> Result<Task, String> {
    fs::read(path)
        .map_err(|e| e.to_string())
        .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|e| e.to_string()))
}

fn load(path: &Path) -> Option<Task> {
    match decode(path) {
        Ok(saved) => Some(saved),
        Err(e) => {
            warn(format!(
                "discarding unreadable scheduled task {}: {e}",
                path.display()
            ));
            remove_file(path);
            None
        }
    }
}

fn remove_file(path: &Path) {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            warn_if_err(Err::<(), _>(e), format!("removing {}", path.display()));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use ralph_core::schedule::{TaskKind, TaskStatus};

    fn task(id: &str) -> Task {
        Task {
            id: id.to_string(),
            kind: TaskKind::Command {
                command: "echo hi".to_string(),
            },
            follow_up: None,
            at: Utc::now(),
            timeout_secs: None,
            status: TaskStatus::Proposed,
            late: false,
            started: None,
            deadline: None,
            repeat: None,
        }
    }

    fn ids(store: &ScheduleStore) -> Vec<String> {
        let mut ids: Vec<String> = store.load_all().into_iter().map(|t| t.id).collect();
        ids.sort();
        ids
    }

    #[test]
    fn saved_records_load_back_and_can_be_removed() {
        let dir = tempfile::tempdir().unwrap();
        let store = ScheduleStore::new(dir.path().join("schedule"));
        let record = task("a");
        store.save(&record).unwrap();
        store.save(&task("b")).unwrap();
        assert_eq!(ids(&store), vec!["a", "b"]);
        store.remove("b");
        store.remove("missing");
        assert_eq!(store.load_all(), vec![record]);
    }

    #[test]
    fn saving_again_replaces_the_record() {
        let dir = tempfile::tempdir().unwrap();
        let store = ScheduleStore::new(dir.path().to_path_buf());
        store.save(&task("a")).unwrap();
        let mut changed = task("a");
        changed.status = TaskStatus::Pending;
        store.save(&changed).unwrap();
        assert_eq!(store.load_all(), vec![changed]);
    }

    #[test]
    fn missing_directory_loads_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = ScheduleStore::new(dir.path().join("none"));
        assert!(store.load_all().is_empty());
    }

    #[test]
    fn corrupt_records_are_deleted_and_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let store = ScheduleStore::new(dir.path().to_path_buf());
        store.save(&task("ok")).unwrap();
        let bad = dir.path().join("bad.json");
        fs::write(&bad, "{nope").unwrap();
        assert_eq!(store.load_all().len(), 1);
        assert!(!bad.exists());
    }

    #[test]
    fn read_all_skips_corrupt_records_and_keeps_them() {
        let dir = tempfile::tempdir().unwrap();
        let store = ScheduleStore::new(dir.path().to_path_buf());
        let record = task("ok");
        store.save(&record).unwrap();
        let bad = dir.path().join("bad.json");
        fs::write(&bad, "{nope").unwrap();
        fs::write(dir.path().join(".partial.json"), "{").unwrap();
        assert_eq!(store.read_all(), vec![record]);
        assert!(bad.exists());
        assert!(ScheduleStore::new(dir.path().join("none"))
            .read_all()
            .is_empty());
    }

    #[test]
    fn temporary_files_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let store = ScheduleStore::new(dir.path().to_path_buf());
        fs::write(dir.path().join(".partial.json"), "{").unwrap();
        assert!(store.load_all().is_empty());
        assert!(dir.path().join(".partial.json").exists());
    }

    #[cfg(unix)]
    #[test]
    fn read_all_does_not_follow_a_symlinked_record() {
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("outside.json");
        fs::write(&target, serde_json::to_vec(&task("linked")).unwrap()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = ScheduleStore::new(dir.path().to_path_buf());
        let record = task("real");
        store.save(&record).unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join("link.json")).unwrap();
        assert_eq!(store.read_all(), vec![record]);
        assert!(dir.path().join("link.json").exists());
        assert_eq!(store.load_all().len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn read_all_rejects_symlinked_collection() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        let store = ScheduleStore::new(target.clone());
        store.save(&task("linked")).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let linked = ScheduleStore::new(link.clone());
        assert!(linked.read_all().is_empty());
        assert_eq!(linked.load_all().len(), 1);
        assert!(link.exists());
    }

    #[cfg(unix)]
    #[test]
    fn read_all_rejects_hardlinks_and_keeps_bad_records() {
        let dir = tempfile::tempdir().unwrap();
        let store = ScheduleStore::new(dir.path().to_path_buf());
        let record = task("real");
        store.save(&record).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("target");
        fs::write(&target, serde_json::to_vec(&task("linked")).unwrap()).unwrap();
        let link = dir.path().join("link.json");
        fs::hard_link(&target, &link).unwrap();
        let bad = dir.path().join("bad.json");
        fs::write(&bad, "{").unwrap();
        assert_eq!(store.read_all(), vec![record]);
        assert!(link.exists());
        assert!(bad.exists());
        assert_eq!(store.load_all().len(), 2);
    }

    #[test]
    fn read_all_sorts_by_filename() {
        let dir = tempfile::tempdir().unwrap();
        let store = ScheduleStore::new(dir.path().to_path_buf());
        let first = task("first");
        let last = task("last");
        fs::write(
            dir.path().join("z.json"),
            serde_json::to_vec(&last).unwrap(),
        )
        .unwrap();
        fs::write(
            dir.path().join("a.json"),
            serde_json::to_vec(&first).unwrap(),
        )
        .unwrap();
        assert_eq!(store.read_all(), vec![first, last]);
    }
}
