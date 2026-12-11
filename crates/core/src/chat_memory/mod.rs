mod archive;
mod claim;
#[cfg(test)]
mod corrupt_tests;
mod decay;
mod facts;
mod fx;
mod history_log;
mod history_stats;
mod index;
mod log;
mod lookup;
#[cfg(test)]
mod marks_tests;
mod nap;
mod notice;
mod range;
mod search;
mod tag;
mod timing;
mod tools;
mod tree;
mod usage;
mod view;

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub use archive::{refresh, write_plan, Archive, ByteSource, IndexWrite, NodeSource};
pub use claim::{
    holder_pid, instance_id, next_lease, parse_lease, store_in_use_message, ChatLease,
};
pub use decay::{build_decay, render_decay, Decay, DecayConfig};
pub use facts::{cover_candidates, cover_size, found_metrics, read_metrics, zoom_metrics, Found};
pub use fx::{
    decode_fx_json, fx_memory_args, fx_nap_reply, fx_tag_reply, fx_usage_record, FxAskOptions,
    FxEffort, FxFailure, FxModel, FxNapError, FxOutcome, FxProvider, FxSelection, FxShot, FxStream,
    FxSystem, FxTagError, FxTokenError, FX_COMMAND, MERGE_SYSTEM,
};
pub use history_log::{
    count_turn_calls, encode_history, history_call_facts, history_call_row, history_error_row,
    history_path, history_tool_named, history_tool_of, history_turn_row, malformed_call,
    next_turn_number, parse_turn_id, resolve_scope, scope_label, turn_id, view_line_ids,
    CallContext, CallMetrics, CallSource, ErrorScope, HistoryKey, HistoryRow, HistoryTool,
    MalformedCall, TurnFacts,
};
pub use history_stats::{
    build_stats, parse_history, parse_timing, render_stats, Parsed, Stats, StatsConfig,
    TimingParsed,
};
pub use index::{
    index_temp_prefix, is_index_temp, Index, LogIndex, NodeSlot, Slot, TreeIndex, INDEX_TEMP_RAND,
    INDEX_TEMP_SUFFIX, LOG_INDEX_FILE, TREE_INDEX_FILE,
};
pub use log::{
    encode_entry, encode_record, entry_or_corrupt, log_tail, parse_log, parse_tree, LogTail,
    CORRUPT_TEXT,
};
pub use lookup::{recall_found, zoom};
pub use nap::{
    agy_nap_reply, check_summary, commit_decision, fallback_summary, nap_source, nap_step,
    nap_summary, nap_system, retry_prompt, AgyNapError, Commit, NapStep, FALLBACK_MARK,
    MAX_NAP_ATTEMPTS,
};
pub use range::{read_range, Mode, RangeRequest, Read};
pub use search::{parse_search_args, search_found, SearchRequest};
pub use tag::{
    after_call, agy_tag_reply, batches, build_batch, context_exclusions, decode_rows, encode_row,
    encode_start, failure_kind, ids_with, isolated, mark_of, next_size, parse_reply,
    restrict_decision, retake, role_label, tag_failure_kind, tag_plan, tag_reply, take_confirmed,
    untagged, CallReply, Flags, Label, Marks, PassHealth, RowKind, TagPlan, TagRow, TagState,
    Verdict, BATCH_LADDER, MAX_PER_PASS, PROMPT_VERSION, TAGS_FILE, TAG_MODEL, TAG_PROMPT,
};
pub use timing::{
    call_facts, encode_timing, nap_call_row, nap_row, timing_path, turn_row, CallOutcome,
    CallVerdict, CuratorError, NapCallFacts, NapStats, NapTimes, TimingKey, TimingRow, TurnTiming,
};
pub use tools::{
    finish_call, handle_request, history_tool, parse_tool_call, tool_definitions, MemoryCall,
    Outcome, Tool,
};
pub use tree::{
    cover, entries_to_shift, estimate_tokens, pending, split_view, tail_lines, verbatim_start,
    view, ViewSplit,
};
pub(crate) use usage::MAIN_HARNESS;
pub use usage::{
    carry_metadata, encode_usage, model_usage_since, reply_entries, subagent_records,
    trigger_entries, usage_record, view_stats, worker_usage_record, writes_usage_row, CallSite,
    LedgerRow, Trigger,
};
pub use view::{
    page, root_view, tree_within, zoom_view, EntryView, NodeView, Page, ZoomChild, ZoomView,
};

pub const SUMMARY_BYTES: usize = 512;
pub const UNAVAILABLE_MARK: &str = "[not summarized] ";
pub const SERVER_NAME: &str = "ralph-chat";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
    Worker,
}

impl Role {
    fn as_str(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Worker => "worker",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NewEntry {
    pub role: Role,
    pub at: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Entry {
    pub role: Role,
    pub at: String,
    pub text: String,
    #[serde(skip)]
    pub corrupt: bool,
}

impl Entry {
    pub fn corrupt() -> Entry {
        Entry {
            role: Role::Worker,
            at: String::new(),
            text: CORRUPT_TEXT.to_string(),
            corrupt: true,
        }
    }

    pub fn is_corrupt(&self) -> bool {
        self.corrupt
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Node {
    pub lo: usize,
    pub hi: usize,
}

#[derive(Debug, Serialize, Deserialize)]
struct Record {
    lo: usize,
    hi: usize,
    text: String,
}

pub type Tree = HashMap<Node, String>;

/// Entries `[start, start + entries.len())` of a log that holds `total`.
#[derive(Debug, Clone, Copy)]
pub struct Window<'a> {
    pub start: usize,
    pub total: usize,
    pub entries: &'a [Entry],
    pub marks: &'a Marks,
}

static NO_MARKS: Marks = Marks::new();

impl<'a> Window<'a> {
    pub fn full(entries: &'a [Entry]) -> Self {
        Window {
            start: 0,
            total: entries.len(),
            entries,
            marks: &NO_MARKS,
        }
    }

    pub fn with_marks(self, marks: &'a Marks) -> Self {
        Window { marks, ..self }
    }

    pub fn get(&self, i: usize) -> Option<&'a Entry> {
        i.checked_sub(self.start).and_then(|k| self.entries.get(k))
    }
}

impl Node {
    pub fn new(lo: usize, hi: usize) -> Result<Node, String> {
        let size = hi.saturating_sub(lo);
        if size == 0 || !size.is_power_of_two() || !lo.is_multiple_of(size) {
            return Err(format!(
                "[{lo},{hi}) is not a block: expected an aligned power-of-two range."
            ));
        }
        Ok(Node { lo, hi })
    }

    pub fn parse(s: &str) -> Result<Node, String> {
        let bad = || format!("'{s}' is not a node id. Use an index like 5 or a range like 4-7.");
        let number = |p: &str| {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad());
            }
            p.parse::<usize>().map_err(|_| bad())
        };
        let node = match s.split_once('-') {
            None => {
                let lo = number(s)?;
                Node::new(lo, lo.checked_add(1).ok_or_else(bad)?)
            }
            Some((a, b)) => {
                let (lo, last) = (number(a)?, number(b)?);
                Node::new(lo, last.checked_add(1).ok_or_else(bad)?)
            }
        };
        node.map_err(|_| format!("{s} is not a node. Copy an id printed by the view, like 16-31."))
    }

    pub fn id(&self) -> String {
        if self.size() == 1 {
            self.lo.to_string()
        } else {
            format!("{}-{}", self.lo, self.hi - 1)
        }
    }

    pub fn size(&self) -> usize {
        self.hi - self.lo
    }

    fn halves(&self) -> (Node, Node) {
        let mid = (self.lo + self.hi) / 2;
        (
            Node {
                lo: self.lo,
                hi: mid,
            },
            Node {
                lo: mid,
                hi: self.hi,
            },
        )
    }

    fn leaf(i: usize) -> Node {
        Node { lo: i, hi: i + 1 }
    }
}

#[cfg(test)]
mod fixtures {
    use super::{encode_entry, Entry, NewEntry, Node, Role};

    pub fn n(lo: usize, hi: usize) -> Node {
        Node { lo, hi }
    }

    pub fn entry(i: usize, len: usize) -> Entry {
        Entry {
            role: if i.is_multiple_of(2) {
                Role::User
            } else {
                Role::Assistant
            },
            at: format!("2026-01-01T00:00:{:02}Z", i % 60),
            text: format!("m{i} {}", "x".repeat(len)),
            corrupt: false,
        }
    }

    pub fn written(entry: &Entry) -> String {
        encode_entry(&NewEntry {
            role: entry.role,
            at: entry.at.clone(),
            text: entry.text.clone(),
        })
        .unwrap()
    }

    pub fn texted(count: usize, text: impl Fn(usize) -> String) -> Vec<Entry> {
        (0..count)
            .map(|i| {
                let mut e = entry(i, 5);
                e.text = text(i);
                e
            })
            .collect()
    }
}
