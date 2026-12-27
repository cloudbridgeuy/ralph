//! `/help`: the chat commands, keys and status bar legend, printed by ralph
//! without a model turn.

use crate::chat::OLDER_VIEW_STEP;
use crate::chat_process::{process_variants, Cache, Ctx, ProcessCell, ResetReason, CACHE_TTL_SECS};
use crate::status_mode::Mode;
use crate::status_segments::Kind;
use serde_json::{json, Value};
use std::path::Path;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Help,
    Web,
    Inbox,
    Watch,
    Schedule,
    Diff,
    Tour,
    Workers,
    Open,
    Hold,
    Nudge,
    SendIt,
    Stage,
    Thread,
    Config,
    View,
    Rerender,
    Answer,
    Read,
    Zoom,
    Recall,
    Search,
    Rules,
    Mute,
    Info,
}

impl Command {
    pub const ALL: [Command; 25] = [
        Command::Help,
        Command::Web,
        Command::Inbox,
        Command::Watch,
        Command::Schedule,
        Command::Diff,
        Command::Tour,
        Command::Workers,
        Command::Open,
        Command::Hold,
        Command::Nudge,
        Command::SendIt,
        Command::Stage,
        Command::Thread,
        Command::Config,
        Command::View,
        Command::Rerender,
        Command::Answer,
        Command::Read,
        Command::Zoom,
        Command::Recall,
        Command::Search,
        Command::Rules,
        Command::Mute,
        Command::Info,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Command::Help => "/help",
            Command::Web => "/web",
            Command::Inbox => "/inbox",
            Command::Watch => "/watch",
            Command::Schedule => "/schedule",
            Command::Diff => "/diff",
            Command::Tour => "/tour",
            Command::Workers => "/workers",
            Command::Open => "/open",
            Command::Hold => "/hold",
            Command::Nudge => "/nudge",
            Command::SendIt => "/send-it",
            Command::Stage => "/stage",
            Command::Thread => "/thread",
            Command::Config => "/config",
            Command::View => "/view",
            Command::Rerender => "/rerender",
            Command::Answer => "/answer",
            Command::Read => "/read",
            Command::Zoom => "/zoom",
            Command::Recall => "/recall",
            Command::Search => "/search",
            Command::Rules => "/rules",
            Command::Mute => "/mute",
            Command::Info => "/info",
        }
    }

    pub fn args(self, line: &str) -> Option<&str> {
        let args = line.strip_prefix(self.name())?;
        let takes_args = self != Command::Config;
        (args.is_empty() || takes_args && args.starts_with(char::is_whitespace)).then_some(args)
    }

    fn usage(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Command::Help => &[
                ("/help", "print this help; starts no turn"),
                (
                    "//<command>",
                    "send the line to the model with one / removed, when the name is a ralph command or close to one; other lines that start with // go as typed; without the second / ralph refuses a mistyped command or help topic: it starts no turn, names the nearest match and puts the corrected line in the prompt, or your own line when several match; a configured skill name and a name close to no command go to the model",
                ),
            ],
            Command::Web => &[("/web", WEB_HELP)],
            Command::Inbox => &[
                (
                    "/inbox",
                    "send every unread worker report to the model, oldest first, in one turn",
                ),
                (
                    "/inbox next | N",
                    "send only report N, its position in /inbox list: oldest first, from 1; next is 1; later positions move up after a send or a drop",
                ),
                ("/inbox list", "list the unread reports with their positions; starts no turn"),
                (
                    "/inbox list --all",
                    "list every unread report and the last 50 that left the queue, newest first, with id and state; starts no turn",
                ),
                ("/inbox peek N", "print report N; removes nothing"),
                (
                    "/inbox peek --all <id>",
                    "print the report with that id from /inbox list --all; removes nothing",
                ),
                ("/inbox drop N", "remove report N without sending it"),
                ("/inbox drop --all", "confirm removal of all unread reports, including questions and blocked workers, without sending them. Keeps reports awaiting a thread merge or drop decision"),
            ],
            Command::Watch => &[
                (
                    "/watch start [--persistent] <cmd> -- <follow-up>",
                    "run <cmd> with sh -c as watch:wN (the lowest free N); the input splits at the last ` -- ` and both parts are required; when <cmd> exits, times out ([chat] watch_timeout_secs, default 1 hour) or is stopped, one report from watch:wN goes to the inbox with the exit code, the last 50 lines of output and the follow-up; it starts a turn only through /inbox or /hold; closing the chat kills every watch and posts nothing",
                ),
                (
                    "/watch start --persistent ...",
                    "save the watch so it runs again with its time left when ralph chat restarts; only /watch stop (or the model's watch_stop) removes it",
                ),
                ("/watch list", "list the active watches and their time left"),
                (
                    "/watch stop <id>",
                    "kill the watch and post its stopped report; <id> is w1 or watch:w1; also removes a persistent one",
                ),
                (
                    "model tools watch_list, watch_stop",
                    "the model lists watches (queued, running or saved) with watch_list; with watch_stop it stops ids or all, like /watch stop, only when your latest message asks; all skips schedule: and /send-it check watches and names them",
                ),
            ],
            Command::Schedule => &[
                (
                    "/schedule [list]",
                    "list the scheduled tasks: id, state, time, time left, command; a repeating task shows its repeat after the time left; starts no turn",
                ),
                (
                    "/schedule cancel <id>",
                    "remove a task, and stop its watch if it runs; for a repeating task it stops all further runs; /schedule creates nothing: the model proposes tasks and you arm each at a y/n prompt",
                ),
                (
                    "model tool schedule, every",
                    "the model can propose a repeating task with every: <dur> or daily HH:MM; at least 10 min for a command, 60 min for a worker; at most 5 repeating tasks; you approve it once and that covers every run; a run missed while the chat was off fires once, late, with no catch-up",
                ),
            ],
            Command::Tour => &[
                ("/tour worker <id>", "write and play a checked code tour of the worker snapshots in Neovim 0.12 or newer inside Rex; one configured writer call may cost money, with writer, model and known usage shown in chat; missing or unsafe plan continues with a notice; tests are unknown without verified logs; queues separately until idle; refuses snapshots with an unknown base; over --connect, serve writes the tour and your machine plays it; use /diff worker <id> if unavailable"),
                ("/tour list", "show titles, descriptions and reopen commands across projects on this machine, newest first"),
                ("/tour list <worker>", "show one worker’s saved tours, even after it closes. Tab completes saved worker IDs"),
                ("/tour search <words>", "find every word in the title, description or worker ID, ignoring case and order. Lists and searches are free and stay in this terminal, even over --connect"),
                ("/tour open <id>", "replay a saved story and its captured code in Rex and Neovim without a worker or another writer call"),
                ("/tour delete <id> --yes", "permanently remove this local copy of the story and source code"),
            ],
            Command::Diff => &[
                (
                    "/diff [last N]",
                    "the newest N finished chat turns combined; N defaults to 1; ralph keeps the last 20 turns",
                ),
                (
                    "/diff ago N",
                    "only the one chat turn N back; ago 1 is the same as last 1",
                ),
                (
                    "/diff worker <id>",
                    "a worker's changes from its spawn to its last turn snapshot, not the live tree",
                ),
                (
                    "/diff worker <id> last N | ago N",
                    "the same windows over the worker's turns",
                ),
                ("/diff now", "the working tree against the index"),
                (
                    "/diff ... <git diff args>",
                    "words that are not now, last N, ago N or worker <id> go to git diff: /diff turn 3 passes turn 3 to git",
                ),
            ],
            Command::Open => &[(
                "/open <worker>",
                "open a live worker checkout in your editor. Waits for the current turn. Local chat only",
            )],
            Command::Workers => &[
                (
                    "/workers",
                    "list live workers: id, harness, state, report (the worker's status and its age when newer than its last report, else the last report), head, +/-, behind; BEHIND counts against local origin/<base>, stale until a fetch; the model gets the same report from its `workers` tool, one line each, instead of inspecting processes; no turn",
                ),
                (
                    "/workers <id>",
                    "one worker in detail with its status and last 5 reports",
                ),
                (
                    "/workers costs",
                    "all-time token totals by harness and model from the global usage record, closed workers included; main is the chat process with its keepalive pings, nap the memory summaries; RUNS counts chat processes, naps or worker sessions; USD is n/a where no price is recorded and the total ends in + when part is unknown; no turn",
                ),
                (
                    "/workers costs [harness|model|role|ticket] [today|7d|all]",
                    "the same totals by harness, harness and model, role or ticket, for today (local midnight), the last 7 days or all time; ticket joins worker rows to their spawn in this store's workers log, other rows are unknown; a cursor worker with no usage row shows unknown, never 0; USD reads reported (from the harness), ~ (estimate from list prices), n/a (no price) or ends in + (part unknown); no turn",
                ),
            ],
            Command::Hold => &[
                (
                    "/hold [<target> ...]",
                    "wait with no prompt; the model suggests it when the next step is waiting and no decision waits on the person, a target is a worker id, watch:<name> or schedule:<id>; with no target any report ends the hold, with several the first report from any of them does; typed with several targets it holds only when every target is listed, otherwise it is a normal message; one unknown target still arms the hold; when it suggests exactly /hold, /hold <target> or /hold <t1> <t2> with every target listed (a bare /hold needs one), ralph enters it at once unless chat.auto_hold is false; the first matching inbox report starts a turn, once; a watch needs the watch: prefix (/hold ci does not match watch:ci); a scheduled task reports as schedule:<id> and its worker as sched-<id>, and schedule:<id> matches both; Tab completes from workers, watches and pending and running schedules; Ctrl-Q or Ctrl-D leaves",
                ),
            ],
            Command::Nudge => &[(
                "/nudge [<id> [text]]",
                "send a worker a request for one line of progress with no model turn, then print what the worker did with it (busy, reported, taken, not started, no reaction after Ns); [text] replaces the default request; with no id it nudges the only running worker, or lists the running ids when there are several; refused while the worker waits on a permission request; while a turn runs it waits in the queue; Tab completes worker ids",
            )],
            Command::SendIt => &[
                (
                    "/send-it <instructions>",
                    "propose a run plan: the model restates the instructions as numbered steps, each with an exit criterion, plus the allowed actions, grants and caps, and stores it; ralph shows the plan and its hash; refused while an approved run is active; bare /send-it prints the usage and default caps ([chat] send_it_max_turns, send_it_max_usd)",
                ),
                (
                    "/send-it status",
                    "show the stored plan, its hash and whether it is approved; starts no turn",
                ),
                (
                    "/send-it edit",
                    "open the plan in the editor; any edit clears the approval; starts no turn",
                ),
                (
                    "/send-it go",
                    "approve the plan whose hash is on screen and run it unattended; counts only when typed at the prompt; the run stops at a cap, a failure, a decision for you, a plan change, a tool the plan does not allow, or when you take over",
                ),
                (
                    "/send-it off",
                    "delete the plan and its approval; during a run it also stops the run; starts no turn",
                ),
                (
                    "/send-it save <name> [<ticket>]",
                    "save the stored plan, approved or not, as template <name> (letters, digits and dashes); <ticket> becomes {ticket}; without it the plan is saved as is; an existing name is replaced; starts no turn",
                ),
                (
                    "/send-it templates",
                    "list the saved templates; starts no turn",
                ),
                (
                    "/send-it <ticket> <name>",
                    "fill template <name> with <ticket> and store it as the plan, not approved; only an exact template name counts, other text is instructions; refused while an approved run is active; starts no turn",
                ),
            ],
            Command::Stage => &[
                (
                    "/stage",
                    "print the stage as a view for you: what needs you, the open items and what runs (workers, watches, schedule, inbox); starts no turn",
                ),
                (
                    "/stage raw",
                    "print the exact stage text the model gets with your turn; starts no turn",
                ),
                (
                    "/stage add <decision|owed|followup> <text>",
                    "add an item as you; the model sees it in its catch-up; starts no turn",
                ),
                (
                    "/stage done <id>",
                    "close item <id> (s4); the model sees it in its catch-up; starts no turn",
                ),
                (
                    "/stage edit <id> <text>",
                    "replace the text of item <id>; the model sees it in its catch-up; starts no turn",
                ),
            ],
            Command::Thread => &[
                (
                    "/thread ls [--merged]",
                    "list active threads (open, parked, and closed awaiting a merge answer; merged threads omitted) with live state (busy, attached, open, parked), current thread *, last message age, fork point, message count, running workers and unread reports, like ralph thread ls; --merged lists the merged threads instead; works in main's chat and in a thread's chat; starts no turn",
                ),
                (
                    "/thread open <name> [--new] [--auto-merge|--auto-drop] [--model <m>]",
                    "open thread <name> in a new Rex block next to this chat, on this chat's store; --new creates a new thread even if an open thread already has that name; from a thread's chat it forks a sibling from main; refused when the thread is merged, parked or already open (use /thread switch <name> to move this chat instead); outside Rex it prints the command to run instead; --auto-merge or --auto-drop (one at most) stores the choice on the thread; --model <m> (sonnet, opus, haiku or claude-*) sets the model its chat runs on, kept for later opens; when its chat is closed, main asks to merge or drop it; with no model call; while a turn runs it runs at once",
                ),
                (
                    "/thread switch <name> [--auto-merge|--auto-drop] [--model <m>]",
                    "switch this chat to thread <name> in the same terminal; an unknown name requires creation flags, which are stored as with /thread open; flags are refused for an existing thread; refused when the thread is merged or parked; local chat restarts on the target and refuses when it is open elsewhere or while workers or watches run; over --connect, ralph serve owns workers and watches, so switching works; scheduled tasks stay saved and do not fire while you are away; while a turn runs it is checked at once, then waits in the queue",
                ),
                (
                    "/thread main",
                    "switch this chat to main in the same terminal; takes no other arguments; refused in main and under the same limits as /thread switch",
                ),
                (
                    "/thread surf",
                    "go back to the thread this chat was on before, main included; run it again to return; same limits as /thread switch; with no earlier thread it says so and stays",
                ),
                (
                    "/thread close [--merge|--drop]",
                    "close this thread's chat and quit ralph, so main asks to merge or drop it; --merge or --drop (one at most) replaces the stored choice; with no flag the stored choice is kept, else merge; a thread's chat only (in main use /thread merge <name> or /thread drop <name>); over --connect the client stays open, goes back to main and asks itself; no model call; while a turn runs it waits in the queue",
                ),
                (
                    "/thread pull <name>",
                    "move thread <name>'s fork point to the end of main, like ralph thread pull; main's chat only, with no model call; refused when the thread's own chat is open, when the thread is merged, parked or unknown, and inside a thread's chat (run /thread main first); the next ralph chat --thread <name> starts with the newer main messages; while a turn runs it runs at once and the new base comes before the reply in flight",
                ),
                (
                    "/thread park <name>",
                    "park thread <name> so it does not open, like ralph thread park; main's chat only, with no model call; refused when the thread's own chat is open, when it has running workers, when it is merged, parked or unknown, and inside a thread's chat (run /thread main first); the thread's saved watches and schedules wait; /thread revive <name> opens it again; while a turn runs it runs at once",
                ),
                (
                    "/thread revive <name>",
                    "open parked thread <name> again, like ralph thread revive; main's chat only, with no model call; refused when the thread is not parked, merged or unknown, and inside a thread's chat (run /thread main first); while a turn runs it runs at once",
                ),
                (
                    "/thread drop <name>",
                    "delete thread <name>'s folder, like ralph thread drop; asks y/n first because it cannot be undone, and Ctrl-C or a closed input aborts; main's chat only, with no model call; refused when the thread's own chat is open, while it has any worker listed (exited ones included), when it is merged or unknown, and inside a thread's chat (run /thread main first); saved watches and schedules of the thread go with it; while a turn runs it is refused; run it at the prompt",
                ),
                (
                    "/thread merge <name>",
                    "squash thread <name> into a digest in main's log (one row, no inbox report) and make the thread read-only, like ralph thread merge; asks y/n first because it makes one paid curator call, up to 3 if the digest is refused; runs in the foreground, so the prompt returns when it ends; main's chat only; refused when the thread's own chat is open, when it has running workers or saved watches or schedules, when it is merged, parked or unknown, and inside a thread's chat (run /thread main first); while a turn runs it waits in the queue",
                ),
                (
                    "/thread merge <name> --view",
                    "post thread <name>'s memory view (at most 100 lines and 64 KB) to main's log (one row, no inbox report) and make the thread read-only; no model call and no confirmation; refused for a thread with no messages, plus the /thread merge <name> refusals",
                ),
            ],
            Command::Config => &[(
                "/config",
                "the config this chat resolved at start: warnings, source files and paths, set RALPH_* and editor or color variables, start flags, and every merged key with its source (default, global, store, env or flag); notes config files changed on disk since start; starts no turn",
            )],
            Command::View => &[(
                "/view [--inline] <file.md>",
                "print a local markdown file with the chat renderer; [chat] view = \"rex-pane\" or \"rex-float\" opens it in a new Rex block or a floating Rex panel instead, and --inline (before or after the path) prints it here whatever that is set to; relative image paths resolve from the file's directory and draw inline where the terminal shows images; mermaid blocks draw as pictures where the terminal shows images and the text stays readable, else as text diagrams; refuses a missing file, a directory, a file that is not .md or .markdown, and a file over 2 MB; Tab completes the path from directories and .md or .markdown files; starts no turn",
            )],
            Command::Rerender => &[(
                "/rerender [N]",
                "print the Nth-last assistant reply again from its stored markdown, with the chat renderer at the current terminal width and [chat] wrap_width; N is 1 or more and defaults to 1, the last reply; counts only assistant replies; directive tags and their text are left out; replies saved by older ralph versions reprint code, diff and mermaid blocks as plain text, and replies saved by this version redraw them as in /view; relative image paths resolve from the directory the chat was started in; works in main and in threads; starts no turn, calls no model and adds nothing to the log; refuses a chat with no reply and an N past the first reply",
            )],
            Command::Answer => &[(
                "/answer <worker> <request> <option>",
                "answer a blocked worker permission request with one of the options in its blocked notice; all three words are required; served only over --connect; starts no turn",
            )],
            Command::Read => &[(
                "/read <id> [raw|summary] [--cursor <c>]",
                "print chat memory messages in order: an index like 5 or a range like 16-40; summary shows the leaf summary of each long message; a long range ends with `next cursor:`, pass it as --cursor with the same id and mode for the next page; the same text as the model's read tool; starts no turn",
            )],
            Command::Zoom => &[(
                "/zoom <id>",
                "open one chat memory node: a block id like 4-7 shows its two halves, an index like 5 the raw message; the same text as the model's zoom tool; starts no turn",
            )],
            Command::Recall => &[(
                "/recall <regex>",
                "list the raw messages that match the case-insensitive regex, newest first, at most 50; the rest of the line is the pattern; the same text as the model's recall tool; starts no turn",
            )],
            Command::Search => &[(
                "/search <words> [--cursor <c>]",
                "rank the raw messages by bare words, \"quoted phrases\" and identifiers such as GUZ-709; more hits end with `next cursor:`, pass it as --cursor with the same words; the same text as the model's search tool, without its role, date and limit filters; starts no turn",
            )],
            Command::Rules => &[(
                "/rules [--cursor <c>]",
                "list the entries the tagging pass labelled rule, newest first, with ids and dates; the same text as search with tag rule; tags exist only for messages written after tagging began, older messages are not listed; lists this chat's own scope, in a thread use `ralph chat history search --tag rule --in main` for main-era rules; more hits end with `next cursor:`, pass it as --cursor; starts no turn",
            )],
            Command::Mute => &[
                (
                    "/mute [sound] [<duration> | until HH:MM]",
                    "silence inbox alerts: sound and notification, or with sound only the sound; no end, a duration like 30m or 2h, or until a local time; never turns on an alert that config or a flag turned off; one mute.json in the root store serves main, its threads, --connect chats and `ralph mute`, and a running chat sees a change on its next poll; starts no turn",
                ),
                ("/mute status", "print the mute and whether sound and notification are on"),
                ("/unmute", "end the mute; starts no turn"),
            ],
            Command::Info => &[(
                "/info",
                "in the prompt pane of ralph chat --connect --prompt: print the pair id, the command that opens an output pane on it, whether an output pane is attached and the thread; other chats say it runs only there; starts no turn",
            )],
        }
    }
}

/// The `@<id> <text>` row. It is not a `/` command, so it has no `Command`
/// variant; `help_text` lists it right after the `/nudge` rows.
const DIRECT: &[(&str, &str)] = &[(
    "@<id> <text>",
    "send <text> to worker <id> as written, with no model turn and no cost; @@ sends a normal message to the model that starts with one @; while a turn runs it waits in the queue",
)];

const CELLS: &[(&str, &str)] = &[
    (
        "!<command>",
        "run the rest of the message as one !shell cell, then send it with its output",
    ),
    (
        "!!<command>",
        "run it as one !shell cell; the output stays local, no turn starts",
    ),
    (
        "```!<runtime> fence",
        "run the block (for example ```!zsh) as a cell before the message goes out",
    ),
];

pub struct KeyHelp {
    /// Comma-separated key labels, such as `Alt-Enter, Ctrl-J`.
    pub keys: &'static str,
    pub effect: &'static str,
}

pub const PROMPT_KEYS: &[KeyHelp] = &[
    KeyHelp {
        keys: "Enter",
        effect: "send the message",
    },
    KeyHelp {
        keys: "Alt-Enter, Ctrl-J",
        effect: "insert a newline",
    },
    KeyHelp {
        keys: "Ctrl-G",
        effect: "edit the draft in [chat] editor, $VISUAL or $EDITOR ([chat] open_editor is for checkouts)",
    },
    KeyHelp {
        keys: "Ctrl-V",
        effect: "paste a clipboard image as [Image #N: path]",
    },
    KeyHelp {
        keys: "Ctrl-Q",
        effect: "stash the draft and clear the prompt; the draft comes back after the next submit",
    },
    KeyHelp {
        keys: "Esc Esc",
        effect: "clear the whole draft (emacs mode)",
    },
    KeyHelp {
        keys: "Suggested reply",
        effect: "the prompt can start filled with a reply the model suggests; Enter sends it; Ctrl-U clears it (Esc Esc too in emacs mode)",
    },
    KeyHelp {
        keys: "Ctrl-Z, Ctrl-O",
        effect: "undo, redo",
    },
    KeyHelp {
        keys: "Tab, Shift-Tab",
        effect: "complete / command names, subcommands, flags, fixed values, worker ids and thread names; after /hold , complete the word under the cursor from this chat's worker ids, watch:<name> and schedule:<id>; after /view , complete the path from directories and .md or .markdown files; on a word starting with ., .., /, ~ or $HOME, complete the path from the working dir, the root or the home dir; Tab opens the menu and moves on, Shift-Tab moves back, Enter takes the pick",
    },
    KeyHelp {
        keys: "Up, Down, Ctrl-R",
        effect: "browse and search the message history",
    },
    KeyHelp {
        keys: "Ctrl-C",
        effect: "quit ralph chat, also with text in the draft",
    },
    KeyHelp {
        keys: "Ctrl-D",
        effect: "quit ralph chat on an empty draft; else delete the character under the cursor",
    },
];

pub const VI_KEYS: &[KeyHelp] = &[
    KeyHelp {
        keys: "Esc",
        effect: "leave insert mode; the footer shows NORMAL",
    },
    KeyHelp {
        keys: "Ctrl-U",
        effect: "clear the whole draft (insert and normal mode)",
    },
    KeyHelp {
        keys: "Alt-Enter, Ctrl-J, Ctrl-V, Ctrl-O, Ctrl-Q, Tab, Shift-Tab",
        effect: "insert mode only; normal mode adds just Ctrl-G and Ctrl-U",
    },
];

pub const TURN_KEYS: &[KeyHelp] = &[
    KeyHelp {
        keys: "Ctrl-C",
        effect: "cancel the turn; the message comes back as the draft",
    },
    KeyHelp {
        keys: "Ctrl-Q",
        effect: "open the queue editor; the turn keeps running, its output is held",
    },
    KeyHelp {
        keys: "Any text",
        effect: "open the queue editor seeded with the text; other keys are dropped",
    },
];

pub const QUEUE_KEYS: &[KeyHelp] = &[
    KeyHelp {
        keys: "Enter",
        effect: "add the text as a queue entry and close the editor",
    },
    KeyHelp {
        keys: "Ctrl-Q",
        effect: "back out: add the draft and hold the queue for the next prompt",
    },
    KeyHelp {
        keys: "Ctrl-D",
        effect: "on an empty draft close the editor and add nothing; else delete the character under the cursor",
    },
    KeyHelp {
        keys: "Ctrl-C",
        effect: "on a non-empty draft clear it, the turn keeps running; on an empty draft cancel the turn and hold the queue",
    },
    KeyHelp {
        keys: "Ctrl-G",
        effect: "edit the queue draft in [chat] editor, $VISUAL or $EDITOR ([chat] open_editor is for checkouts). The turn keeps running",
    },
    KeyHelp {
        keys: "Ctrl-V",
        effect: "off here: no image paste",
    },
];

pub const HOLD_KEYS: &[KeyHelp] = &[KeyHelp {
    keys: "Ctrl-Q, Ctrl-D, Ctrl-C",
    effect: "leave the hold and return to the prompt; Ctrl-C does not quit the chat",
}];

/// Status bar segments in the order they are explained.
pub const SEGMENTS: [Kind; 14] = [
    Kind::Mode(Mode::Idle),
    Kind::Name,
    Kind::Thread,
    Kind::Model,
    Kind::Queue(Mode::Idle),
    Kind::Hold(Mode::Idle),
    Kind::Mail(Mode::Idle),
    Kind::Workers,
    Kind::Watches,
    Kind::Schedule,
    Kind::Stage,
    Kind::Mute,
    Kind::Process(Mode::Idle),
    Kind::Cost(Mode::Idle),
];

/// Modes in the order `status_mode::mode` tries them.
pub const MODES: [Mode; 5] = [Mode::Hold, Mode::Nap, Mode::Inbox, Mode::Work, Mode::Idle];

pub const RESETS: [ResetReason; 3] = [
    ResetReason::Tokens,
    ResetReason::Turns,
    ResetReason::Restart,
];

fn segment_help(kind: Kind) -> (&'static str, &'static str) {
    match kind {
        Kind::Mode(_) => ("mode block", "HOLD, NAP, INBOX, WORK or IDLE (below)"),
        Kind::Hold(_) => (
            "from <source>",
            "only during /hold: the source it waits for, or anyone",
        ),
        Kind::Queue(_) => (
            "turn running · QUEUED N",
            "only in the queue editor: turn state and queued entries; HELD N after a back-out; short forms running · QN, ▶ QN, done · QN, ✓ QN",
        ),
        Kind::Mail(_) => ("📬 N unread", "worker reports waiting; /inbox sends them"),
        Kind::Name => ("name", "the chat session name"),
        Kind::Thread => ("thread <name>", "the thread this chat is"),
        Kind::Model => ("model", "the model: its alias at start, the resolved id after a turn"),
        Kind::Workers => ("workers", "each worker and its state"),
        Kind::Watches => ("watch <id> <left>", "running watches and their time left"),
        Kind::Schedule => (
            "sched <id> <HH:MM>",
            "armed scheduled tasks: the one task and its time, N scheduled, or SN",
        ),
        Kind::Stage => ("stage N", "open stage items the model tracks; /stage prints them"),
        Kind::Mute => ("muted until HH:MM", "inbox alerts muted by /mute or ralph mute; sound off when only the sound is"),
        Kind::Process(_) => ("process cell", "the live claude process (below)"),
        Kind::Cost(_) => (
            "$4.12 (+0.31)",
            "session total over the claude processes since this chat started; the delta is the last turn's cost; nap cost is not included",
        ),
    }
}

fn mode_help(mode: Mode) -> &'static str {
    match mode {
        Mode::Hold => "/hold waits for a matching inbox report",
        Mode::Nap => "a nap compresses the memory tree",
        Mode::Inbox => "worker reports are unread",
        Mode::Work => "a worker is running, busy or waits for permission, or a watch exists",
        Mode::Idle => "none of the above",
    }
}

fn reset_help(reason: ResetReason) -> &'static str {
    match reason {
        ResetReason::Tokens => {
            "the context reached [chat] reset_tokens, or claude's context was full"
        }
        ResetReason::Turns => "the process reached [chat] reset_turns",
        ResetReason::Restart => {
            "the process died, or a turn failed or was cancelled, so claude restarted"
        }
    }
}

/// The cell the process legend shows, rendered by the status bar formatter.
const EXAMPLE_PROCESS: ProcessCell = ProcessCell {
    turn: 12,
    max_turns: 30,
    ctx: Ctx::Percent(62),
    cache: Cache::Left {
        minutes: 41,
        write_heavy: true,
    },
    reset: None,
    shift: Some(9),
    cost: None,
};

fn process_parts() -> Vec<(String, String)> {
    vec![
        (
            "T12/30".into(),
            "turns on the live claude process over [chat] reset_turns; 0 with no live process"
                .into(),
        ),
        (
            "ctx 62%".into(),
            "the last turn's context tokens over [chat] reset_tokens; – when unknown".into(),
        ),
        (
            "cache 41m".into(),
            format!(
                "estimated minutes left of the prompt cache ({} min TTL from the last reply or keepalive ping); cold when none",
                CACHE_TTL_SECS / 60
            ),
        ),
        (
            "!".into(),
            "the last turn wrote at least half of its input to the cache (a cache rebuild)".into(),
        ),
        (
            "shift ~9 msg".into(),
            format!(
                "about 9 entries until the older view moves to the next {OLDER_VIEW_STEP}-entry cut"
            ),
        ),
    ]
}

const INDENT: &str = "  ";
const GAP: &str = "  ";
const STACKED_INDENT: &str = "      ";
/// A section narrower than this for its text puts the text under the label.
const MIN_TEXT_WIDTH: usize = 30;

/// Splits a word wider than `width` into pieces that fit.
fn pieces(word: &str, width: usize) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut piece = String::new();
    for c in word.chars() {
        if !piece.is_empty() && piece.width() + c.width().unwrap_or(0) > width {
            pieces.push(std::mem::take(&mut piece));
        }
        piece.push(c);
    }
    pieces.push(piece);
    pieces
}

pub(crate) fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace().flat_map(|word| pieces(word, width)) {
        if !line.is_empty() && line.width() + 1 + word.width() > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(&word);
    }
    lines.push(line);
    lines
}

fn indented(out: &mut String, first: &str, rest: &str, lines: Vec<String>) {
    for (i, line) in lines.iter().enumerate() {
        out.push_str(if i == 0 { first } else { rest });
        out.push_str(line);
        out.push('\n');
    }
}

fn rows(out: &mut String, rows: &[(String, String)], width: usize) {
    let label = rows.iter().map(|(left, _)| left.width()).max().unwrap_or(0);
    let column = INDENT.len() + label + GAP.len();
    let text_width = width.saturating_sub(column);
    for (left, right) in rows {
        if text_width >= MIN_TEXT_WIDTH {
            let first = format!("{INDENT}{left}{}{GAP}", " ".repeat(label - left.width()));
            indented(out, &first, &" ".repeat(column), wrap(right, text_width));
        } else {
            let label_width = width.saturating_sub(INDENT.len());
            indented(out, INDENT, INDENT, wrap(left, label_width));
            let text_width = width.saturating_sub(STACKED_INDENT.len());
            indented(out, STACKED_INDENT, STACKED_INDENT, wrap(right, text_width));
        }
    }
}

fn section(out: &mut String, title: &str, lines: Vec<(String, String)>, width: usize) {
    if !out.is_empty() {
        out.push('\n');
    }
    indented(out, "", "", wrap(title, width));
    rows(out, &lines, width);
}

fn pairs(table: &[(&str, &str)]) -> Vec<(String, String)> {
    table
        .iter()
        .map(|(left, right)| (left.to_string(), right.to_string()))
        .collect()
}

fn keys(table: &[KeyHelp]) -> Vec<(String, String)> {
    table
        .iter()
        .map(|key| (key.keys.to_string(), key.effect.to_string()))
        .collect()
}

pub fn help_with_store(width: usize, store: &Path) -> String {
    format!("{}\n\n{}", store_line(store), overview_text(width))
}

fn store_line(store: &Path) -> String {
    format!("Store: {}", store.display())
}

/// The help, wrapped to `width` columns.
pub fn help_text(width: usize) -> String {
    let mut out = String::new();
    let commands = Command::ALL
        .iter()
        .flat_map(|command| {
            let mut rows = pairs(command.usage());
            if *command == Command::Nudge {
                rows.extend(pairs(DIRECT));
            }
            rows
        })
        .collect();
    section(
        &mut out,
        "Commands (ralph answers these itself)",
        commands,
        width,
    );
    cells_sections(&mut out, width);
    keys_sections(&mut out, width);
    status_sections(&mut out, width);
    out
}

fn cells_sections(out: &mut String, width: usize) {
    section(out, "Cells", pairs(CELLS), width);
}

const KEY_TABLES: [(&str, &[KeyHelp]); 5] = [
    ("Keys at the prompt", PROMPT_KEYS),
    ("Keys with [chat] edit_mode = \"vi\"", VI_KEYS),
    ("Keys during a turn", TURN_KEYS),
    ("Keys in the queue editor", QUEUE_KEYS),
    ("Keys during /hold", HOLD_KEYS),
];

struct StatusTable {
    title: &'static str,
    columns: [&'static str; 2],
    example: Option<String>,
    rows: Vec<(String, String)>,
}

fn keys_sections(out: &mut String, width: usize) {
    for (title, table) in KEY_TABLES {
        section(out, title, keys(table), width);
    }
}

fn status_tables() -> [StatusTable; 3] {
    let segments = SEGMENTS
        .iter()
        .map(|kind| {
            let (name, text) = segment_help(*kind);
            (name.to_string(), text.to_string())
        })
        .collect();
    let modes = MODES
        .iter()
        .map(|mode| (mode.label().to_string(), mode_help(*mode).to_string()))
        .collect();
    let mut process = process_parts();
    process.extend(RESETS.iter().map(|reason| {
        (
            format!("↻ {}", reason.label()),
            format!("first turn after a reset: {}", reset_help(*reason)),
        )
    }));
    let example = process_variants(&EXAMPLE_PROCESS)
        .into_iter()
        .next()
        .unwrap_or_default();
    [
        StatusTable {
            title: "Status bar, left to right",
            columns: ["Field", "What it shows"],
            example: None,
            rows: segments,
        },
        StatusTable {
            title: "Mode block (first match wins)",
            columns: ["Mode", "When"],
            example: None,
            rows: modes,
        },
        StatusTable {
            title: "Process cell",
            columns: ["Part", "Meaning"],
            example: Some(example),
            rows: process,
        },
    ]
}

fn status_sections(out: &mut String, width: usize) {
    for table in status_tables() {
        let title = match table.example {
            Some(example) => format!("{}: {example} (shorter forms drop parts)", table.title),
            None => table.title.to_string(),
        };
        section(out, &title, table.rows, width);
    }
}

const TOOL_WIDTH: usize = 1000;

const IMAGES_HELP: &str = "\
Images
![alt](/absolute/path) in a reply draws PNG, JPEG, GIF or WebP inline in Rex, Ghostty and kitty; tmux needs allow-passthrough on.
Only local files draw; http(s) and data: URLs stay text.
Drawing is off with NO_COLOR, in pipes and in unsupported terminals: the raw ![alt](path) text shows.
A missing file, a file over 10 MiB or one that can't be decoded prints [image: alt (path)].
Under each drawn image a dim line with its full path shows; in terminals with OSC 8 links, click it to open the file.
Ctrl-V pastes a clipboard image as [Image #N: path].
";

fn topic_name(command: Command) -> &'static str {
    command.name().trim_start_matches('/')
}

fn topic_list() -> String {
    Command::ALL.map(topic_name).join(", ")
}

pub const WEB_HELP: &str = "/web prints a login link for the root store on 127.0.0.1. /web --tailscale adds Tailscale. /web --lan lists private IPv4 addresses without binding. /web --lan <IP> adds that IP; --tailscale can be combined. /web stop stops the view. LAN HTTP is plaintext and exposes the token, cookie and store data. The view survives thread switches until /web stop, root store change or client exit. No browser opens.";

pub fn help_tool() -> Value {
    json!({
        "name": "help",
        "description": format!("ralph chat's own /help: its commands, cells, keys and status bar legend. Call it when the user asks how ralph itself works, then answer from its text. Without topic it returns the full help; topic returns one command's section: {}. Topic `config` explains ralph's settings file (path, precedence, sections); `config <section>` returns one section such as `config chat`. Topic `images` explains how a reply shows an image. Topic `spec` explains the closed catalog and schema for fenced `spec` blocks. Topic `serve` explains `ralph serve`, `--print-socket`, and `ralph chat --connect`. Topics `keys`, `cells` and `status` return the key tables, the cell shorthands and the status bar legend. {}", topic_list(), WEB_HELP),
        "inputSchema": {
            "type": "object",
            "properties": {
                "topic": {"type": "string", "description": "A command name such as diff or /diff, `keys`, `cells`, `status`, `images`, `spec`, `serve`, `config`, or `config <section>`. Omit it for the full help."}
            }
        }
    })
}

pub fn help_topic(topic: Option<&str>) -> Result<String, String> {
    let Some(topic) = topic.map(str::trim).filter(|topic| !topic.is_empty()) else {
        return Ok(help_text(TOOL_WIDTH));
    };
    let section = Section::parse(topic).ok_or_else(|| {
        format!(
            "Unknown help topic '{topic}'. Topics: {}, {}, config <section>.",
            topic_list(),
            TOPIC_NAMES.join(", ")
        )
    })?;
    Ok(section_text(section, TOOL_WIDTH))
}

mod completion;
mod config;
mod overview;
mod pages;
mod reference;
mod serve;
mod terminal;
mod topic;

pub use config::{config_help, config_topic};
use config::{config_sections, CONFIG_DOC};
pub use overview::{overview_text, Brief, Entry, Group};
pub use pages::{keys_page_text, status_bar_page_text};
pub use reference::reference_text;
use serve::serve_help;
use topic::section_text;
pub use topic::{local_help, topic_names, Section, Topic, TOPIC_NAMES};

#[cfg(test)]
mod pages_tests;
#[cfg(test)]
mod tests;
