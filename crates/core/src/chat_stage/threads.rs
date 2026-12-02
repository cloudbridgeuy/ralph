use crate::chat_thread::{AutoMode, ThreadId, ThreadLabel, ThreadMeta};
use crate::chat_thread_auto::Refusal;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MergeState {
    Closed,
    Refused(Refusal),
    Open,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeThread {
    pub name: ThreadLabel,
    pub state: MergeState,
}

fn merge_state(meta: &ThreadMeta) -> Option<MergeState> {
    if meta.auto != Some(AutoMode::Merge) || meta.merged.is_some() || meta.parked.is_some() {
        return None;
    }
    Some(match (&meta.refused, meta.closed) {
        (_, true) => MergeState::Closed,
        (Some(refusal), false) => MergeState::Refused(refusal.clone()),
        (None, false) => MergeState::Open,
    })
}

fn rank(state: &MergeState) -> u8 {
    match state {
        MergeState::Closed => 0,
        MergeState::Refused(_) => 1,
        MergeState::Open => 2,
    }
}

pub fn merge_threads(threads: &[(ThreadId, ThreadMeta)]) -> Vec<MergeThread> {
    let mut merges: Vec<MergeThread> = threads
        .iter()
        .filter_map(|(name, meta)| {
            Some(MergeThread {
                name: meta.label(name),
                state: merge_state(meta)?,
            })
        })
        .collect();
    merges.sort_by(|a, b| {
        rank(&a.state)
            .cmp(&rank(&b.state))
            .then_with(|| a.name.as_str().cmp(b.name.as_str()))
    });
    merges
}

pub(super) fn row_words(state: &MergeState) -> &'static str {
    match state {
        MergeState::Closed => "auto-merge closed, awaiting y/n",
        MergeState::Refused(_) => "auto-merge refused, kept",
        MergeState::Open => "auto-merge open",
    }
}

pub(super) fn turn_line(threads: &[MergeThread]) -> Option<String> {
    let entries: Vec<String> = threads
        .iter()
        .map(|thread| match &thread.state {
            MergeState::Refused(refusal) => format!(
                "{} {} ({})",
                thread.name,
                row_words(&thread.state),
                refusal.reason.headline()
            ),
            state => format!("{} {}", thread.name, row_words(state)),
        })
        .collect();
    (!entries.is_empty()).then(|| format!("threads: {}", entries.join("; ")))
}

#[cfg(test)]
mod tests;
