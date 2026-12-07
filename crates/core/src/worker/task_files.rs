use super::WORKERS_DIR;
use std::path::{Path, PathBuf};

pub fn task_dir_path(store: &Path, id: &str) -> PathBuf {
    store.join(WORKERS_DIR).join(format!("{id}.task"))
}

pub fn worker_config_path(store: &Path, id: &str) -> PathBuf {
    store.join(WORKERS_DIR).join(format!("{id}.json"))
}

pub fn worker_settings_path(store: &Path, id: &str) -> PathBuf {
    store.join(WORKERS_DIR).join(format!("{id}.settings.json"))
}

pub fn close_remove_paths(store: &Path, id: &str) -> Vec<PathBuf> {
    vec![
        task_dir_path(store, id),
        worker_config_path(store, id),
        worker_settings_path(store, id),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_task_dir_sits_beside_the_worker_files() {
        assert_eq!(
            task_dir_path(Path::new("/s"), "A"),
            PathBuf::from("/s/workers/A.task")
        );
    }

    #[test]
    fn the_worker_config_sits_beside_the_worker_files() {
        assert_eq!(
            worker_config_path(Path::new("/s"), "A"),
            PathBuf::from("/s/workers/A.json")
        );
    }

    #[test]
    fn close_remove_paths_include_the_claude_settings_file() {
        assert!(close_remove_paths(Path::new("/s"), "A")
            .contains(&PathBuf::from("/s/workers/A.settings.json")));
    }

    #[test]
    fn close_removes_the_task_dir_and_the_config() {
        assert_eq!(
            close_remove_paths(Path::new("/s"), "A"),
            vec![
                PathBuf::from("/s/workers/A.task"),
                PathBuf::from("/s/workers/A.json"),
                PathBuf::from("/s/workers/A.settings.json")
            ]
        );
    }
}
