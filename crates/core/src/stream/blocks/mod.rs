mod block_builders;
mod call_tool;
mod chat_tools;
mod collector;
mod cutter;
mod diff;
mod files;
mod find_tools;
mod memory_view;
mod output_block;
mod result_handlers;
mod roster;
mod snapshot_capture;
mod subagent;
mod types;
mod utils;
mod worker_view;

#[cfg(test)]
mod subagent_tests;
#[cfg(test)]
mod test_helpers;

pub use block_builders::input_str;
pub use call_tool::{CallToolInvocation, CallToolPermissions, CallToolResult, CatalogToolName};
pub use chat_tools::{chat_call, chat_op, chat_reply, ChatCall, ChatOp, ChatReply, StageNumber};
pub use collector::{LiveOutput, StreamCollector};
pub use cutter::BlockCutter;
pub use diff::edit_diff;
pub use files::Files;
pub use find_tools::{FindToolsFound, FoundTool, MAX_ROWS as MAX_FIND_TOOLS_ROWS};
pub use memory_view::{call_line, result_lines, Ink, MemoryCall, MemoryTool, Span};
pub use output_block::{
    extract_response_text, GrepInvocationBuilder, ImageFile, OutputBlock, ToolInvocationBlock,
    ToolInvocationVariant, ToolResultBlock, ToolResultVariant,
};
pub use result_handlers::Snapshot;
pub use roster::{parse_roster, PendingIds, Roster, RosterRow};
pub use subagent::{classify_subagent, LaunchMode, SubagentInvocation, SubagentResult};
pub use types::{
    EditSnapshot, KeyArgument, NotebookSnapshot, StreamProcessorResult, VerboseToolsConfig,
    WriteSnapshot,
};
pub use utils::{extract_key_argument, truncate_multiline, truncate_string};
pub use worker_view::{
    worker_call, worker_op, worker_reply, CloseMode, Preview, TicketKey, WorkerCall, WorkerOp,
    WorkerReply,
};
