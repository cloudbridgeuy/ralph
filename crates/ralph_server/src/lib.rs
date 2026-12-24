#![cfg_attr(not(test), deny(clippy::unwrap_used))]
#![cfg_attr(not(test), deny(clippy::too_many_arguments))]

pub(crate) mod acp_log;
pub(crate) mod acp_worker;
pub use acp_worker::one_shot::{
    run as run_agy_one_shot, run_cancellable as run_agy_one_shot_cancellable, AcpOneShot,
    OneShotError, OneShotRequest,
};
pub(crate) mod agent_pid;
pub mod backoff;
pub mod chat;
pub(crate) mod claude_cleanup;
pub(crate) mod claude_worker;
pub(crate) mod codex_usage;
pub(crate) mod codex_worker;
pub mod config;
pub(crate) mod cursor_cleanup;
pub(crate) mod cursor_mcp_auth;
pub mod cursor_owner;
pub(crate) mod cursor_sweep;
pub use cursor_sweep::CursorPassLeftovers;
pub(crate) mod cursor_usage;
pub mod disk_files;
pub mod git_probe;
pub mod history_log;
pub mod hook_bridge;
pub mod invoke;
pub(crate) mod json_file;
pub mod ledger;
pub mod list_rows;
pub(crate) mod opencode_usage;
pub mod opencode_worker;
pub(crate) mod outcome_log;
pub mod paths;
pub mod permission_queue;
pub mod private_file;
pub(crate) mod process_tree;
pub mod schedule_rearm;
pub mod schedule_store;
pub mod snapshot;
pub mod subprocess;
pub mod timing;
pub mod tool_path;
pub(crate) mod transport;
pub(crate) mod verified_agents;
pub mod version_drift;
pub mod warn;
pub mod watch_requests;
pub mod watch_store;
pub mod watches;
pub mod wire;
pub mod worker_changes;
pub mod worker_events;
pub mod worker_facts;
pub mod worker_mcp;
pub(crate) mod worker_shell;
pub mod worker_usage;
pub mod worker_verify;
pub mod workers;
