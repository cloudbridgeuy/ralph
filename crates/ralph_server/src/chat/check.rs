use crate::chat::memory::Store;
use ralph_core::worker::{HeadlessState, WorkerId};
use ralph_core::worker_check::{logged_reports, CheckMemory};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Instant;

#[derive(Default)]
pub struct CheckState {
    pub memory: CheckMemory,
    pub nudges: HashMap<String, Option<String>>,
    pub reports: HashMap<String, String>,
    pub heartbeats: HashMap<String, HeadlessState>,
    pub claude_alive: HashSet<String>,
    pub claude_dead: HashSet<String>,
    pub unmarked: BTreeMap<WorkerId, Instant>,
}

impl CheckState {
    pub fn seeded(store: &Store) -> Self {
        Self {
            reports: store
                .load()
                .map(|(entries, _)| logged_reports(&entries))
                .unwrap_or_default(),
            ..Self::default()
        }
    }
}
