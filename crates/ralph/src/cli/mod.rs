//! CLI argument parsing for ralph.
//!
//! This module defines the command-line interface using clap derive macros.
//! It provides the main CLI struct and all subcommand definitions.

use clap::{Parser, Subcommand};
use ralph_core::chat_memory::{FxEffort, FxModel};
use ralph_core::chat_pair::PairId;
use ralph_core::chat_surf::Place;
use ralph_core::chat_thread::ThreadRef;
use ralph_core::inbox_post::validate_source;
use ralph_core::serve_access::ConnectTarget;
use ralph_core::worker::WorkerId;
use std::path::PathBuf;

mod mute;
mod serve;
mod usage;
pub use mute::MuteArgs;
pub use serve::{LogDetail, ServeArgs};
pub use usage::{UsageArgs, UsageCommand};

#[cfg(test)]
mod tests;

pub const NAP_TIMEOUT_SECS: u64 = 240;
pub const MERGE_TIMEOUT_SECS: u64 = 600;
pub const TAG_TIMEOUT_SECS: u64 = 600;

fn parse_chat_model(value: &str) -> Result<FxModel, String> {
    FxModel::parse(value).map_err(|error| error.to_string())
}

fn parse_chat_effort(value: &str) -> Result<FxEffort, String> {
    FxEffort::parse(value).map_err(|error| error.to_string())
}

#[derive(Parser, Debug)]
#[command(author, version = crate::version::current())]
#[command(propagate_version = true)]
#[command(
    about = "Chat with Claude from the terminal: persistent memory, background workers, rich rendering.",
    long_about = "Chat with Claude from the terminal: persistent memory, background workers, rich rendering.

Bare `ralph` runs `ralph chat`: one long-running chat whose memory is a compressed tree of \
summaries, kept small by a background nap pass. From chat, Claude can start workers (claude, \
cursor, codex, agy or opencode) in Git worktrees or shared folders and watch \
long-running commands. Their reports land in the chat inbox.

`ralph serve` keeps a chat store open on a Unix socket for `ralph chat --connect`, `ralph thread` manages side chats, `ralph wire` \
records harness traffic, `ralph worker verify` checks a worker agent, and `ralph upgrade` \
installs the latest release."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(clap::Args, Debug)]
pub struct OpenArgs {
    #[arg(value_parser = WorkerId::parse, help = "Live worker ID")]
    pub id: WorkerId,
    #[arg(long, value_name = "DIR", value_hint = clap::ValueHint::DirPath, help = "Chat store directory (default: ./.ralph)")]
    pub store: Option<PathBuf>,
    #[arg(long, value_parser = ThreadRef::parse, help = "Thread name or ID (default: main chat)")]
    pub thread: Option<ThreadRef>,
}

#[cfg(test)]
#[test]
fn open_arguments_have_help() {
    use clap::CommandFactory;
    let command = Cli::command();
    let open = command.find_subcommand("open").unwrap();
    let args: Vec<_> = open
        .get_arguments()
        .filter(|arg| !arg.is_hide_set())
        .collect();
    assert!(!args.is_empty());
    for arg in args {
        let help = arg.get_help().or_else(|| arg.get_long_help());
        assert!(
            help.is_some_and(|text| !text.to_string().trim().is_empty()),
            "{}",
            arg.get_id()
        );
    }
}

#[derive(clap::ValueEnum, Clone, Debug)]
pub enum OpenCompletion {
    Threads,
    Workers,
}

#[derive(clap::Args, Debug)]
pub struct OpenCompletionArgs {
    pub kind: OpenCompletion,
    #[arg(long, value_hint = clap::ValueHint::DirPath)]
    pub store: Option<PathBuf>,
    #[arg(long, value_parser = ThreadRef::parse)]
    pub thread: Option<ThreadRef>,
}

/// Available subcommands.
#[derive(Subcommand, Debug)]
pub enum Commands {
    /// List available syntax highlighting themes.
    ///
    /// Shows all built-in themes that can be used with the --theme flag.
    /// Custom .tmTheme files can also be loaded by specifying a file path.
    Themes,

    #[command(about = "Open a live worker checkout in your editor.")]
    Open(OpenArgs),

    #[command(name = "__complete-open", hide = true)]
    CompleteOpen(OpenCompletionArgs),

    /// Print the licence notices of the bundled syntax grammars.
    Licenses,

    /// Chat with a persistent, compressed memory.
    ///
    /// Runs when no subcommand is given. One Claude process serves the chat,
    /// started with a compressed view of the chat so far, stored under
    /// ./.ralph.
    Chat(Box<ChatArgs>),

    #[command(
        about = "Record the wire traffic of an LLM harness through a local proxy.",
        long_about = "Starts a local HTTP proxy that forwards every request to the provider \
unchanged and records one line per call under a session directory. Prompts are \
stored in plaintext. Export the printed base URL variable before starting the \
harness; ralph never sets it."
    )]
    Wire(WireArgs),

    #[command(
        about = "Serve the local web API on 127.0.0.1 behind a per-run token.",
        long_about = "Starts a local HTTP server on 127.0.0.1 and prints a URL with a random \
per-run token. Every request needs that token and a Host header that names the bound address. \
The command runs in the foreground until Ctrl-C."
    )]
    Web(WebArgs),

    #[command(
        about = "Manage chat threads: ls, watch, drop, merge, park, revive, pull.",
        long_about = "A thread is a named side chat forked from the main chat: `ralph chat --thread <NAME>` \
creates or opens it under <store>/threads/<NAME>; add `--model <MODEL>` to run its chat on a different model. These subcommands work without starting a chat."
    )]
    Thread(ThreadArgs),

    #[command(
        about = "Deliver a report from an outside program to a chat inbox.",
        long_about = "Subcommands write to a chat store's inbox without starting a chat."
    )]
    Inbox(InboxArgs),

    #[command(
        about = "Inspect ralph's config file.",
        long_about = "Subcommands inspect config.toml without starting a chat."
    )]
    Config(ConfigArgs),

    #[command(
        about = "Mute chat alerts from outside a chat.",
        long_about = "Writes or removes the store's mute.json; running chats pick it up on their next poll."
    )]
    Mute(MuteArgs),

    #[command(
        about = "Check a worker agent against ralph's local spec.",
        long_about = "Subcommands exercise the installed worker agent (agy, cursor, codex, claude or opencode) without starting a chat."
    )]
    Worker(WorkerArgs),

    #[command(
        about = "Install the latest ralph release from GitHub.",
        long_about = "Checks the latest GitHub release, downloads the archive for this platform, \
verifies its .sha256, and atomically replaces the running binary. Refuses on a dev build (installed \
from source) unless --force. Running chats and workers keep the old build until they restart."
    )]
    Upgrade(UpgradeArgs),

    #[command(
        about = "Report what ralph spent: daily, by kind, store, harness, model, ticket, run, thread or send-it run, and cache hits.",
        long_about = "Reads the global usage ledger (read-only) and prints a text report. Bare `ralph usage` is the daily view."
    )]
    Usage(UsageArgs),

    #[command(
        about = "Show a markdown file with chat rendering, in a pager.",
        long_about = "Renders a .md or .markdown file as `/view` does and sends it to `[chat] view_pager` \
(default `less -r`; `none` prints and waits for q). Output that is not a terminal is printed with no pager."
    )]
    View(ViewCommandArgs),

    #[command(
        about = "Keep one chat store open for `ralph chat --connect`, on a Unix socket or a tailnet URL.",
        long_about = "Keeps one chat store and its open threads running in a long-lived foreground \
process so workers, watches, schedules and chats survive terminals closing, with several \
`ralph chat --connect` clients attaching. Serves `--store <DIR>` or `./.ralph` in the current \
directory (refuses when RALPH_CHAT_STORE is set, or in the home directory without `--store`). \
Listens on `~/.ralph/run/serve-<key12>/serve.sock` (where `<key12>` is the first 12 hex \
of SHA-256 of the canonical store path; `--print-socket` prints the path and exits). `--tailscale` \
or `--listen ADDR:PORT` also listens on a tailnet or loopback address behind a bearer token; \
`--print-url` prints the `ralph://` URLs with the token. Runs in the foreground until Ctrl-C, SIGTERM or SIGHUP. Guide: https://cloudbridgeuy.github.io/ralph/guide/ralph-serve.html"
    )]
    Serve(ServeArgs),

    #[command(hide = true)]
    ChatMcp(ChatMcpArgs),

    #[command(hide = true)]
    ChatNap(ChatNapArgs),

    #[command(hide = true)]
    ChatTag(ChatTagArgs),

    #[command(hide = true, name = "__mermaid")]
    Mermaid(MermaidArgs),

    #[command(hide = true)]
    WorkerMcp(WorkerMcpArgs),

    #[command(hide = true)]
    HookBridge(HookBridgeArgs),
}

#[derive(clap::Args, Debug)]
pub struct ViewCommandArgs {
    #[arg(help = "The .md or .markdown file to show")]
    pub file: String,
    #[arg(long, help = "Also read config.toml from this chat store")]
    pub store: Option<PathBuf>,
}

#[derive(clap::Args, Debug)]
pub struct UpgradeArgs {
    #[arg(
        long,
        help = "Report the installed and latest versions; download nothing"
    )]
    pub check: bool,
    #[arg(long, help = "Replace a dev build, even with an older release")]
    pub force: bool,
}

#[derive(clap::Args, Debug)]
pub struct WorkerArgs {
    #[command(subcommand)]
    pub command: WorkerCommand,
}

#[derive(clap::ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyAgent {
    Agy,
    Cursor,
    Codex,
    Claude,
    Opencode,
}

#[derive(Subcommand, Debug)]
pub enum WorkerCommand {
    #[command(
        about = "Run the local spec against the installed agent and record a passing version.",
        long_about = "Runs the agent in a fresh temporary directory and prints PASS or FAIL per \
check. Exits non-zero when any blocking check fails. The free spec checks the version, handshake (or spawn), \
login and session setup without sending a prompt. --live adds one prompt, one permission \
round-trip and one cancel, which use model calls; a failed or unknown cancel never fails the \
spec. A full pass records the version in verified-agents.json, which silences the version \
warning for that version."
    )]
    Verify {
        #[arg(value_enum, help = "Agent to verify")]
        agent: VerifyAgent,
        #[arg(long, help = "Also run the checks that send prompts to the model")]
        live: bool,
        #[arg(
            long,
            requires = "live",
            help = "With agy --live, start agy with its yolo permission flag"
        )]
        yolo: bool,
        #[arg(
            long,
            hide = true,
            value_name = "VERSION",
            requires = "inbox",
            conflicts_with = "live"
        )]
        drift: Option<String>,
        #[arg(long, hide = true, value_name = "DIR", requires = "drift")]
        inbox: Option<PathBuf>,
    },
    #[command(hide = true)]
    DriftCheck {
        #[arg(long, value_name = "DIR")]
        inbox: PathBuf,
    },
}

#[derive(clap::Args, Debug)]
pub struct InboxArgs {
    #[command(subcommand)]
    pub command: InboxCommand,
}

#[derive(Subcommand, Debug)]
pub enum InboxCommand {
    #[command(
        about = "Post a text report to a chat store's inbox as external:<SOURCE>.",
        long_about = "Reads the text of the report from FILE, or from stdin when FILE is `-`, and writes it to <STORE>/inbox. \
The text must be UTF-8, not empty, and at most 65536 bytes; ralph never truncates. The store must be an existing chat store \
(a folder with log.jsonl, LOCK or CHAT); nothing is created. A running chat shows the report as unread; a closed chat shows it at the next start."
    )]
    Post {
        #[arg(long, value_name = "DIR", help = "Existing chat store to post to")]
        store: PathBuf,
        #[arg(
            long,
            value_name = "SOURCE",
            value_parser = parse_source,
            help = "Sender name; the report shows as external:<SOURCE>"
        )]
        from: String,
        #[arg(value_name = "FILE|-", help = "Report text file, or - for stdin")]
        input: PathBuf,
    },
}

fn parse_source(s: &str) -> Result<String, String> {
    validate_source(s).map(|()| s.to_string())
}

#[derive(clap::Args, Debug)]
pub struct ThreadArgs {
    #[command(subcommand)]
    pub command: ThreadCommand,

    #[arg(
        long,
        value_name = "DIR",
        global = true,
        help = "Chat store directory (default: RALPH_CHAT_STORE, then ./.ralph)"
    )]
    pub store: Option<PathBuf>,
}

#[derive(Subcommand, Debug)]
pub enum ThreadCommand {
    #[command(
        about = "List active threads with live state (busy, attached, open, parked); pass --merged to list merged threads."
    )]
    Ls {
        #[arg(long, help = "List merged threads instead of active ones")]
        merged: bool,
    },
    #[command(
        about = "Delete a thread's folder. Refuses while a chat uses it, while it lists any worker, or once it is merged."
    )]
    Drop {
        #[arg(value_parser = ThreadRef::parse, help = "Thread name or id")]
        name: ThreadRef,
    },
    #[command(
        about = "Squash a thread into main: the configured curator writes a digest (up to 3 calls) that is written to main's log; the thread stays read-only."
    )]
    Merge {
        #[arg(value_parser = ThreadRef::parse, help = "Thread name or id")]
        name: ThreadRef,
        #[arg(
            long,
            alias = "rebase",
            help = "Post the thread's labelled memory view (100 lines, at most 64 KB) to main's log instead of a curator digest; no model call."
        )]
        view: bool,
    },
    #[command(
        about = "Park a thread: it refuses to open, so its watches and schedules pause, until revive. Refuses while a chat or a worker uses it."
    )]
    Park {
        #[arg(value_parser = ThreadRef::parse, help = "Thread name or id")]
        name: ThreadRef,
    },
    #[command(about = "Revive a parked thread, so it opens again.")]
    Revive {
        #[arg(value_parser = ThreadRef::parse, help = "Thread name or id")]
        name: ThreadRef,
    },
    #[command(
        about = "Draw main and the threads forked from it as a graph: fork points, merge landings, and parked, dropped and open threads. No model call."
    )]
    Log,
    #[command(
        about = "Move a thread's fork point to main's current end; its next chat starts with main's newer messages. Refuses while its chat is open."
    )]
    Pull {
        #[arg(value_parser = ThreadRef::parse, help = "Thread name or id")]
        name: ThreadRef,
    },
    #[command(
        about = "Watch live threads, workers and items waiting on you in a read-only full-screen pane."
    )]
    Watch {
        #[arg(
            long,
            value_name = "SOCK|URL",
            value_parser = ConnectTarget::parse,
            conflicts_with = "store",
            help = "Attach to a running `ralph serve` on the Unix socket SOCK or a ralph:// URL"
        )]
        connect: Option<ConnectTarget>,
    },
}

#[derive(clap::Args, Debug)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub command: ConfigCommand,
}

#[derive(Subcommand, Debug)]
pub enum ConfigCommand {
    #[command(
        about = "Check config.toml for errors, unknown keys, and bad values.",
        long_about = "Parses config.toml and reports unknown keys, invalid values, and settings \
that chat would reject or ignore at startup. Exits 1 when any error is found. A missing file at \
the default path is fine; defaults apply. With --store, also checks <DIR>/config.toml on its own \
and then the merged result."
    )]
    Check {
        #[arg(long, help = "Config file to check instead of the default path")]
        path: Option<PathBuf>,
        #[arg(
            long,
            help = "Chat store directory; also check its config.toml and the merged result"
        )]
        store: Option<PathBuf>,
    },
    #[command(
        about = "Show the merged config with the source of each value.",
        long_about = "Prints every setting of the merged config with its source: default, global \
(config.toml in the config directory) or store (<DIR>/config.toml). A setting whose environment \
variable is set is marked. Command-line flags do not apply to this command, so they are not shown."
    )]
    Show {
        #[arg(
            long,
            help = "Chat store directory whose config.toml overrides the global file"
        )]
        store: Option<PathBuf>,
    },
}

#[derive(clap::ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireProvider {
    Anthropic,
    Openai,
}

#[derive(clap::Args, Debug, Clone)]
#[command(args_conflicts_with_subcommands = true)]
pub struct WireArgs {
    #[command(subcommand)]
    pub command: Option<WireCommand>,

    #[arg(
        long,
        value_enum,
        default_value = "anthropic",
        help = "Provider to proxy (anthropic or openai)"
    )]
    pub provider: WireProvider,

    #[arg(
        long,
        default_value_t = 0,
        help = "Port on 127.0.0.1 (0 picks a free port)"
    )]
    pub port: u16,

    #[arg(
        long,
        value_name = "URL",
        help = "Upstream base URL (default: the provider's)"
    )]
    pub upstream: Option<String>,

    #[arg(
        long,
        value_name = "PATH",
        help = "Directory for session folders (default: <tmp>/ralph-wire)"
    )]
    pub dir: Option<PathBuf>,

    #[arg(long, help = "Also store the decoded SSE events of each response")]
    pub responses: bool,
}

#[derive(Subcommand, Debug, Clone)]
pub enum WireCommand {
    #[command(about = "Show one row per inference call of a session, plus totals.")]
    Ls(WireLsArgs),

    #[command(about = "Show the prompt segments, parameters, and usage of one recorded call.")]
    Show(WireShowArgs),

    #[command(
        about = "Explain why a call missed the prompt cache by diffing it against an earlier one."
    )]
    Diff(WireDiffArgs),

    #[command(about = "List recorded sessions.")]
    Sessions(WireSessionsArgs),
}

#[derive(clap::Args, Debug, Clone)]
pub struct WireLsArgs {
    #[arg(
        long,
        value_name = "ID",
        help = "Session to show (default: the latest)"
    )]
    pub session: Option<String>,

    #[arg(
        long,
        value_name = "PATH",
        help = "Directory holding session folders (default: <tmp>/ralph-wire)"
    )]
    pub dir: Option<PathBuf>,

    #[arg(long, help = "Also show non-inference calls")]
    pub all: bool,

    #[arg(long, help = "Print JSON instead of a table")]
    pub json: bool,
}

#[derive(clap::Args, Debug, Clone)]
pub struct WireShowArgs {
    #[arg(value_name = "N", help = "Call number (seq) as printed by `wire ls`")]
    pub n: u64,

    #[arg(
        long,
        value_name = "ID",
        help = "Session to show (default: the latest)"
    )]
    pub session: Option<String>,

    #[arg(
        long,
        value_name = "PATH",
        help = "Directory holding session folders (default: <tmp>/ralph-wire)"
    )]
    pub dir: Option<PathBuf>,

    #[arg(long, help = "Print JSON instead of a table")]
    pub json: bool,
}

#[derive(clap::Args, Debug, Clone)]
pub struct WireDiffArgs {
    #[arg(
        value_name = "A",
        help = "Earlier call (seq); with B omitted, the call to explain"
    )]
    pub a: u64,

    #[arg(value_name = "B", help = "Later call (seq) to compare against A")]
    pub b: Option<u64>,

    #[arg(
        long,
        value_name = "ID",
        help = "Session to show (default: the latest)"
    )]
    pub session: Option<String>,

    #[arg(
        long,
        value_name = "PATH",
        help = "Directory holding session folders (default: <tmp>/ralph-wire)"
    )]
    pub dir: Option<PathBuf>,

    #[arg(long, help = "Print JSON instead of a table")]
    pub json: bool,
}

#[derive(clap::Args, Debug, Clone)]
pub struct WireSessionsArgs {
    #[arg(
        long,
        value_name = "PATH",
        help = "Directory holding session folders (default: <tmp>/ralph-wire)"
    )]
    pub dir: Option<PathBuf>,

    #[arg(long, help = "Print JSON instead of a table")]
    pub json: bool,
}

#[derive(clap::Args, Debug)]
pub struct MermaidArgs {
    #[arg(long, required_unless_present = "picture")]
    pub width: Option<usize>,
    #[arg(long, conflicts_with = "width")]
    pub picture: bool,
}

#[derive(clap::Args, Debug)]
pub struct ChatArgs {
    #[command(subcommand)]
    pub command: Option<ChatCommand>,

    #[arg(
        long,
        value_name = "DIR",
        global = true,
        help = "Chat store directory (default: RALPH_CHAT_STORE, then ./.ralph)"
    )]
    pub store: Option<std::path::PathBuf>,

    #[arg(
        long,
        value_name = "SOCK|URL",
        value_parser = ConnectTarget::parse,
        conflicts_with_all = [
            "thread", "store", "name", "new_thread", "model", "effort", "recent_history_tokens",
            "skills", "permission_mode", "worktree_dir",
        ],
        help = "Attach to a running `ralph serve` on the Unix socket SOCK or a ralph:// URL",
        long_help = "Attach to a running `ralph serve` on the Unix socket SOCK (default on the \
serve host: `~/.ralph/run/serve-<key12>/serve.sock`, printed by `ralph serve --store <DIR> --print-socket`; \
also works over an SSH-forwarded Unix socket), or on a `ralph://HOST:PORT/?token=<64hex>` URL \
printed by `ralph serve --store <DIR> --tailscale --print-url`. Treat the URL like an SSH \
private key. Several clients may attach to one serve; Ctrl-D \
detaches without stopping serve. Conflicts with local store, thread, model and harness flags."
    )]
    pub connect: Option<ConnectTarget>,

    #[arg(
        long,
        requires = "connect",
        help = "With --connect: show only the status line and the prompt, never the transcript",
        long_help = "With --connect: a prompt pane. It shows only the status line and the prompt, \
and never prints the transcript, turn output or replies. The status line shows the pair ID that \
an output pane follows. One pair ID takes one prompt pane."
    )]
    pub prompt: bool,

    #[arg(
        long,
        value_name = "ID",
        requires = "prompt",
        value_parser = PairId::parse,
        help = "With --prompt: the pair ID to claim (default: two generated words, such as calm-otter)"
    )]
    pub pair: Option<PairId>,

    #[arg(
        long,
        requires = "connect",
        conflicts_with = "prompt",
        help = "With --connect: show what a prompt pane does, and never read chat input",
        long_help = "With --connect: an output pane. It shows the sent messages, the replies, the \
turn results and the notices of the prompt pane that holds the pair ID, and it moves with that \
pane to another thread. Without --follow it takes the only connected prompt pane. It waits for a \
prompt pane that is not there yet, says when the prompt pane leaves, and attaches again when it \
returns. It never reads chat input: Ctrl-C or Ctrl-D only detaches it."
    )]
    pub output: bool,

    #[arg(
        long,
        value_name = "ID",
        requires = "output",
        value_parser = PairId::parse,
        help = "With --output: the pair ID of the prompt pane to follow"
    )]
    pub follow: Option<PairId>,

    #[arg(
        long,
        value_name = "NAME",
        help = "Session name for the status bar and terminal title; a label only, it does not separate stores"
    )]
    pub name: Option<String>,

    #[arg(
        long,
        value_name = "NAME",
        global = true,
        value_parser = ThreadRef::parse,
        help = "Create or open the side chat <NAME>, forked from main"
    )]
    pub thread: Option<ThreadRef>,

    #[arg(
        long = "new",
        requires = "thread",
        help = "Create a new thread even if an open thread already has that name"
    )]
    pub new_thread: bool,

    /// Thread this chat was on before; ralph sets it when it switches threads.
    #[arg(long, hide = true, value_parser = Place::parse)]
    pub earlier: Option<Place>,

    #[arg(
        long,
        value_name = "MODEL",
        value_parser = parse_chat_model,
        help = "Model or alias for the selected chat harness (stored on a thread)"
    )]
    pub model: Option<FxModel>,

    #[arg(
        long,
        value_name = "EFFORT",
        value_parser = parse_chat_effort,
        help = "Reasoning effort override for the fx chat harness"
    )]
    pub effort: Option<FxEffort>,

    #[arg(
        long,
        value_name = "TOKENS",
        help = "Token budget for the newest messages shown verbatim in the memory view; 0 turns it off"
    )]
    pub recent_history_tokens: Option<usize>,

    #[arg(
        long,
        value_name = "COLUMNS",
        help = "Cap the wrap width of replies, reports and the prompt; 0 means the terminal width"
    )]
    pub wrap_width: Option<usize>,

    #[arg(
        long = "skill",
        value_name = "PATH",
        help = "Add a skill directory; repeatable"
    )]
    pub skills: Vec<std::path::PathBuf>,

    #[arg(
        long,
        value_name = "MODE",
        help = "Permission mode for chat turns (default: auto)"
    )]
    pub permission_mode: Option<String>,

    #[arg(
        long,
        value_name = "DIR",
        help = "Where spawned workers get their git worktrees (default: .worktrees in the repo root)"
    )]
    pub worktree_dir: Option<String>,

    #[arg(long, help = "Play no sound when a report reaches the inbox")]
    pub no_inbox_sound: bool,

    #[arg(long, help = "Send no notification when a report reaches the inbox")]
    pub no_inbox_notification: bool,

    #[arg(long, help = "Skip the recap of the previous session at start")]
    pub skip_summary: bool,
}

#[derive(Subcommand, Debug)]
pub enum ChatCommand {
    #[command(
        about = "Print the chat memory the way the model's read, zoom, recall and search tools see it.",
        long_about = "Answers from the store with no model and no turn, with the same text as the \
model's tool. It takes only a shared read lock, so it works while a chat runs on the same store. \
read <id> [raw|summary] pages a range such as 16-40; zoom <id> opens a node such as 4-7 or 5; \
recall <regex> lists matching messages; search <words> ranks messages. read and search end a \
partial page with `next cursor:`; pass it back as --cursor."
    )]
    History(HistoryArgs),
}

#[derive(clap::Args, Debug)]
#[command(args_conflicts_with_subcommands = true, arg_required_else_help = true)]
pub struct HistoryArgs {
    #[command(subcommand)]
    pub stats: Option<HistorySub>,

    #[arg(value_enum, required = true, help = "Model tool to run")]
    pub tool: Option<HistoryTool>,

    #[arg(
        required_unless_present = "tag",
        help = "The id, pattern or words, as in the chat slash command; search may omit them with --tag"
    )]
    pub words: Vec<String>,

    #[arg(
        long,
        help = "The `next cursor:` value from the last read or search page"
    )]
    pub cursor: Option<String>,

    #[arg(
        long,
        value_name = "LABEL",
        help = "Search only messages tagged rule, decision or approval; search then needs no words"
    )]
    pub tag: Option<String>,

    #[arg(
        long = "in",
        value_name = "THREAD",
        help = "Recall or search in main or a named thread instead of this chat"
    )]
    pub scope: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum HistorySub {
    #[command(
        about = "Report how the model used the history tools: calls, weak searches, reach and timing.",
        long_about = "Reads analytics/history.jsonl and analytics/timing.jsonl from the store. \
It calls no model and costs nothing."
    )]
    Stats(StatsArgs),
    #[command(
        about = "Check whether repeated compression makes old decisions harder to find.",
        long_about = "Reads log.jsonl, tree.jsonl and tags.jsonl from the store. It tests how \
many key tokens of tagged and untagged anchor messages survive in each summary level, whether \
search and recall still reach them, and whether a summary keeps their #id. It calls no model and \
costs nothing. The era split is approximate."
    )]
    Decay(DecayArgs),
}

#[derive(clap::Args, Debug)]
pub struct DecayArgs {
    #[arg(
        long = "max-anchors",
        value_name = "N",
        default_value_t = 200,
        help = "Most anchor messages to test, tagged ones first"
    )]
    pub max_anchors: usize,
}

#[derive(clap::Args, Debug)]
pub struct StatsArgs {
    #[arg(
        long,
        value_name = "SECS",
        default_value_t = 120,
        help = "Seconds between two calls that start a new chain"
    )]
    pub gap: u64,

    #[arg(
        long = "few-hits",
        value_name = "N",
        default_value_t = 2,
        help = "A search with at most N hits counts as weak"
    )]
    pub few_hits: u64,
}

#[derive(clap::ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryTool {
    Read,
    Zoom,
    Recall,
    Search,
}

impl HistoryTool {
    pub fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Zoom => "zoom",
            Self::Recall => "recall",
            Self::Search => "search",
        }
    }
}

#[derive(clap::Args, Debug)]
pub struct ChatMcpArgs {
    #[arg(long, value_name = "DIR")]
    pub store: std::path::PathBuf,

    #[arg(long, value_name = "PATH")]
    pub socket: std::path::PathBuf,
}

#[derive(clap::Args, Debug)]
pub struct WorkerMcpArgs {
    #[arg(long, value_name = "WORKER")]
    pub id: String,

    #[arg(long, value_name = "DIR")]
    pub inbox: std::path::PathBuf,

    #[arg(long, value_name = "PATH")]
    pub owner: Option<std::path::PathBuf>,

    #[arg(long, value_name = "DIR")]
    pub worktree: Option<std::path::PathBuf>,

    #[arg(long)]
    pub once_per_turn: bool,

    #[arg(long)]
    pub wakes_after_turn: bool,
}

#[derive(clap::Args, Debug)]
pub struct HookBridgeArgs {
    #[arg(long, value_name = "PATH")]
    pub socket: std::path::PathBuf,
}

#[derive(clap::Args, Debug)]
pub struct ChatNapArgs {
    #[arg(long, value_name = "DIR")]
    pub store: std::path::PathBuf,

    #[arg(long, value_name = "ID")]
    pub run: Option<String>,

    #[arg(long, default_value_t = NAP_TIMEOUT_SECS)]
    pub timeout: u64,
}

#[derive(clap::Args, Debug, Clone)]
pub struct WebArgs {
    #[arg(long, value_name = "DIR")]
    pub store: Option<std::path::PathBuf>,

    #[arg(
        long,
        help = "Port on 127.0.0.1 (0 picks a free port); overrides [web] port"
    )]
    pub port: Option<u16>,

    #[arg(long, help = "Also listen on the Tailscale IPv4 address")]
    pub tailscale: bool,
}

#[derive(clap::Args, Debug)]
pub struct ChatTagArgs {
    #[arg(long, value_name = "DIR")]
    pub store: std::path::PathBuf,

    #[arg(long, value_name = "ID")]
    pub run: Option<String>,

    #[arg(long, default_value_t = TAG_TIMEOUT_SECS)]
    pub timeout: u64,
}
