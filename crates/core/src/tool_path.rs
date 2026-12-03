use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, PoisonError};

static RESOLVED: Mutex<Option<HashMap<String, PathBuf>>> = Mutex::new(None);

pub fn find_in(name: &str, path: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path)
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

pub fn tool(name: &str) -> PathBuf {
    let mut resolved = RESOLVED.lock().unwrap_or_else(PoisonError::into_inner);
    resolved
        .get_or_insert_with(HashMap::new)
        .entry(name.to_string())
        .or_insert_with(|| {
            std::env::var_os("PATH")
                .and_then(|path| find_in(name, &path))
                .unwrap_or_else(|| PathBuf::from(name))
        })
        .clone()
}

pub fn tool_command(name: &str) -> Command {
    Command::new(tool(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_in_skips_missing_directories_and_keeps_path_order() {
        let path = OsStr::new("/ralph-no-such-dir:/bin:/usr/bin");
        assert_eq!(find_in("sh", path), Some(PathBuf::from("/bin/sh")));
    }

    #[test]
    fn find_in_is_none_when_absent() {
        assert_eq!(find_in("ralph-no-such-tool", OsStr::new("/bin")), None);
    }

    #[test]
    fn tool_falls_back_to_the_bare_name() {
        assert_eq!(
            tool("ralph-no-such-tool"),
            PathBuf::from("ralph-no-such-tool")
        );
    }
}
