use crate::config::CodexSection;
use crate::workers::{common_dir, git_dir};
use ralph_core::worker::{
    codex_sandbox, scheduled_sandbox_mode, write_paths, Sandbox, SandboxMode,
};
use std::fs;
use std::path::Path;

pub(super) fn configured_sandbox(
    codex: &CodexSection,
    cwd: &Path,
    scheduled: bool,
) -> Result<Sandbox, String> {
    let mode = scheduled_sandbox_mode(scheduled, codex.sandbox_mode()?);
    if mode != Some(SandboxMode::WorkspaceWrite) {
        return Ok(codex_sandbox(mode, cwd, None));
    }
    if !scheduled {
        return Ok(common_dir(cwd).map_or_else(
            |_| Sandbox {
                mode,
                ..Sandbox::default()
            },
            |common| codex_sandbox(mode, &common, None),
        ));
    }
    let common = common_dir(cwd).map_err(|err| err.to_string())?;
    let git_dir = git_dir(cwd).map_err(|err| err.to_string())?;
    let paths = write_paths(&common, &git_dir)?;
    fs::create_dir_all(&paths.scratch)
        .map_err(|err| format!("could not create {}: {err}", paths.scratch.display()))?;
    Ok(codex_sandbox(mode, &common, Some(&paths)))
}
