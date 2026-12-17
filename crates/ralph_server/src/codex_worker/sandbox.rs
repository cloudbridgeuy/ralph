use crate::config::CodexSection;
use crate::workers::{common_dir, contained_write_paths};
use ralph_core::worker::{codex_sandbox, scheduled_sandbox_mode, Sandbox, SandboxMode};
use std::path::Path;

pub(super) fn configured_sandbox(
    codex: &CodexSection,
    cwd: &Path,
    scheduled: bool,
    placement: Option<&ralph_core::worker::SpawnPlacement>,
) -> Result<Sandbox, String> {
    let mode = scheduled_sandbox_mode(scheduled, codex.sandbox_mode()?);
    if mode != Some(SandboxMode::WorkspaceWrite) {
        return Ok(codex_sandbox(mode, cwd, None));
    }
    if matches!(
        placement,
        Some(ralph_core::worker::SpawnPlacement::InPlace { .. }) | None
    ) && !scheduled
    {
        return Ok(Sandbox {
            mode,
            ..Sandbox::default()
        });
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workers::Workers;
    use ralph_core::worker::{spawn_record_path, SessionRecord, SpawnPlacement};

    #[test]
    fn resume_grants_no_git_root_or_snapshots_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = std::fs::canonicalize(dir.path()).unwrap();
        let session = SessionRecord::parse(
            &serde_json::json!({
                "cwd":cwd,"inbox":cwd.join("inbox"),"store":cwd,"session_id":"s"
            })
            .to_string(),
        )
        .unwrap();
        let codex = CodexSection {
            sandbox: Some("workspace-write".into()),
            ..Default::default()
        };
        let placement = SpawnPlacement::InPlace { dir: cwd.clone() };
        crate::cursor_owner::write_file(
            &spawn_record_path(&cwd, "A"),
            &serde_json::to_string(&placement).unwrap(),
        )
        .unwrap();
        assert!(!Workers::resume_git(&cwd, "A", "codex", &session).unwrap());
        assert!(Workers::resume_git(&cwd, "A", "cursor", &session).is_err());
        assert!(Workers::resume_git(
            &cwd,
            "A",
            "codex",
            &SessionRecord {
                scheduled: true,
                ..session
            }
        )
        .is_err());
        let sandbox = configured_sandbox(&codex, &cwd, false, Some(&placement)).unwrap();
        assert_eq!(sandbox.mode, Some(SandboxMode::WorkspaceWrite));
        assert!(sandbox.writable_roots.is_empty());
    }

    #[test]
    fn a_redirected_cwd_cannot_resume() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = std::fs::canonicalize(dir.path()).unwrap();
        let path = cwd.join("child");
        std::os::unix::fs::symlink(&cwd, &path).unwrap();
        let session = SessionRecord::parse(
            &serde_json::json!({
                "cwd":path,"inbox":cwd.join("inbox"),"store":cwd,"session_id":"s"
            })
            .to_string(),
        )
        .unwrap();
        let placement = SpawnPlacement::InPlace { dir: path };
        crate::cursor_owner::write_file(
            &spawn_record_path(&cwd, "A"),
            &serde_json::to_string(&placement).unwrap(),
        )
        .unwrap();
        assert!(Workers::resume_git(&cwd, "A", "codex", &session).is_err());
    }
}
