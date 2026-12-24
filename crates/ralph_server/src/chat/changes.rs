use crate::config::AppConfig;
use crate::snapshot::Snapshotter;
use ralph_core::changes::{
    ref_prefix, resolve_range, ChangeFormat, ChangeRequest, ScopeQuery, SnapshotRange,
};
use ralph_core::snapshot::{snapshots_enabled, SnapshotBase, CHAT_OWNER};
use std::path::Path;

const SNAPSHOTS_OFF: &str = "snapshots are off ([changes] enabled = false)";
const NO_SNAPSHOTS: &str = "no snapshots";

fn changes_enabled() -> Result<(), String> {
    let config = AppConfig::load().map_err(|e| format!("Could not load config: {e}"))?;
    if snapshots_enabled(Some(config.changes.enabled)) {
        Ok(())
    } else {
        Err(SNAPSHOTS_OFF.to_string())
    }
}

fn resolve(
    store: &Path,
    cwd: &Path,
    request: &ChangeRequest<ScopeQuery>,
) -> Result<(Snapshotter, ChangeRequest, SnapshotRange), String> {
    if let ScopeQuery::Worker { worker, .. } = &request.scope {
        let record = crate::workers::read_spawn(store, worker).map_err(|e| e.to_string())?;
        if matches!(
            record.map(|r| r.placement),
            Some(ralph_core::worker::SpawnPlacement::InPlace { .. })
        ) {
            return Err("no snapshots for an in-place worker".into());
        }
    }
    changes_enabled()?;
    let snapshotter =
        Snapshotter::open(store, cwd, CHAT_OWNER).ok_or_else(|| NO_SNAPSHOTS.to_string())?;
    let refs = snapshotter
        .refs(&ref_prefix(&request.scope))
        .map_err(|e| format!("Could not list snapshots: {e}"))?;
    if refs.trim().is_empty() {
        return Err(NO_SNAPSHOTS.to_string());
    }
    let (resolved, range) = resolve_range(request, &refs)?;
    Ok((snapshotter, resolved, range))
}

fn to_base(snapshotter: &Snapshotter, range: &SnapshotRange) -> Option<SnapshotBase> {
    range
        .to
        .as_deref()
        .and_then(|to| snapshotter.snapshot_base(to))
}

pub fn run_changes(
    store: &Path,
    cwd: &Path,
    request: &ChangeRequest<ScopeQuery>,
) -> Result<String, String> {
    let (snapshotter, resolved, range) = resolve(store, cwd, request)?;
    let base = to_base(&snapshotter, &range);
    snapshotter
        .render_diff(&resolved, &range, base)
        .map_err(|e| format!("Could not diff snapshots: {e}"))
}

/// Resolve a chat or worker scope to a rebase-adjusted snapshot range for `/diff`.
pub fn resolve_diff(
    store: &Path,
    cwd: &Path,
    scope: ScopeQuery,
) -> Result<(Snapshotter, SnapshotRange, Option<&'static str>), String> {
    let (snapshotter, range) = diff_inputs(store, cwd, scope)?;
    let base = to_base(&snapshotter, &range);
    let (range, note) = snapshotter.adjust_range(&range, base);
    Ok((snapshotter, range, note))
}

pub fn diff_inputs(
    store: &Path,
    cwd: &Path,
    scope: ScopeQuery,
) -> Result<(Snapshotter, SnapshotRange), String> {
    let request = ChangeRequest {
        scope,
        format: ChangeFormat::Stat,
        paths: Vec::new(),
        max_bytes: None,
    };
    let (snapshotter, _, range) = resolve(store, cwd, &request)?;
    Ok((snapshotter, range))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_inputs_span_spawn_to_latest_before_adjustment() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let store = dir.path().join("store");
        std::fs::create_dir(&repo).unwrap();
        assert!(std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success());
        let snapshotter = Snapshotter::open(&store, &repo, CHAT_OWNER).unwrap();
        let refs = [
            "refs/ralph/workers/A/turn-0",
            "refs/ralph/workers/A/turn-1",
            "refs/ralph/workers/A/turn-2",
        ];
        for (turn, reference) in refs.iter().enumerate() {
            std::fs::write(repo.join("change.txt"), turn.to_string()).unwrap();
            snapshotter.snapshot(reference).unwrap();
        }
        let (actual, range) = diff_inputs(
            &store,
            &repo,
            ScopeQuery::Worker {
                worker: "A".into(),
                window: None,
            },
        )
        .unwrap();
        assert_eq!(actual.side(), snapshotter.side());
        assert_eq!(range.from, refs[0]);
        assert_eq!(range.to.as_deref(), Some(refs[2]));
    }

    #[test]
    fn shared_changes_never_read_old_worker_refs() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let path = ralph_core::worker::spawn_record_path(store, "A");
        crate::cursor_owner::write_file(&path, r#"{"placement":"in_place","dir":"/tmp"}"#).unwrap();
        let scope = ScopeQuery::Worker {
            worker: "A".into(),
            window: None,
        };
        assert_eq!(
            resolve_diff(store, store, scope).err().unwrap(),
            "no snapshots for an in-place worker"
        );
    }
}
