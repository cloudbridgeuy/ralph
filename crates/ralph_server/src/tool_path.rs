use ralph_core::tool_path::find_in;
use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, PoisonError};

static RESOLVED: Mutex<Option<HashMap<String, PathBuf>>> = Mutex::new(None);

fn is_executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

fn tool(name: &str) -> PathBuf {
    let mut resolved = RESOLVED.lock().unwrap_or_else(PoisonError::into_inner);
    resolved
        .get_or_insert_with(HashMap::new)
        .entry(name.to_string())
        .or_insert_with(|| {
            std::env::var_os("PATH")
                .and_then(|path| find_in(name, &path, is_executable))
                .unwrap_or_else(|| PathBuf::from(name))
        })
        .clone()
}

pub fn tool_command(name: &str) -> Command {
    Command::new(tool(name))
}
