use crate::config::CodexSection;
use crate::workers::{common_dir, contained_write_paths};
use ralph_core::worker::{codex_sandbox, scheduled_sandbox_mode, Sandbox, SandboxMode};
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
    let paths = contained_write_paths(cwd)?;
    Ok(codex_sandbox(mode, &common, Some(&paths)))
}
