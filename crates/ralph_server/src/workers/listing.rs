use super::exit_scope;
use crate::cursor_owner::owner_facts;
use crate::opencode_worker::entry_ids;
use ralph_core::chat_status::Listed;
use ralph_core::chat_thread::StoreOwner;
use ralph_core::worker::{
    ChildState, HarnessId, Ownership, AGY_OWNER_DIR, CLAUDE_OWNER_DIR, CODEX_OWNER_DIR,
    CURSOR_OWNER_DIR,
};
use std::path::Path;

const OWNER_DIRS: [(HarnessId, &str); 4] = [
    (HarnessId::Agy, AGY_OWNER_DIR),
    (HarnessId::Cursor, CURSOR_OWNER_DIR),
    (HarnessId::Codex, CODEX_OWNER_DIR),
    (HarnessId::Claude, CLAUDE_OWNER_DIR),
];

pub fn store_owners(store_dir: &Path) -> Vec<StoreOwner> {
    OWNER_DIRS
        .iter()
        .flat_map(|&(harness, dir)| {
            entry_ids(store_dir, dir)
                .into_iter()
                .filter_map(move |name| {
                    let (_, facts) = owner_facts(&store_dir.join(dir).join(&name))?;
                    let mut entry = Listed::headless(&name, harness);
                    observe_exit(store_dir, &mut entry);
                    Some(StoreOwner { entry, facts })
                })
        })
        .collect()
}

pub(super) fn observe_exit(store_dir: &Path, entry: &mut Listed) {
    if let Some(worker) = entry
        .worker_mut()
        .filter(|worker| worker.kind != HarnessId::ClaudeTmux)
    {
        let exit = exit_scope(store_dir, worker.id.as_str());
        worker.child = ChildState::observed(Ownership::Held, exit.as_ref());
    }
}
