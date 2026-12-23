# Threads Guide

A thread is a named side chat forked from the main chat. Use it to follow one topic without filling main's memory. This guide shows the tasks.
It describes the behaviour of the current release.

## Create and open a thread

A thread has no separate create command. Open it by name and ralph creates it on first use.

- In a terminal: `ralph chat --thread <name>`.
- In main's chat inside Rex: `/thread open <name>`. It opens the thread in a new Rex block next to main.
- In a thread's chat inside Rex: `/thread open <name>`. It opens a new thread forked from main, next to this one.
- In any chat (main or a thread) outside Rex: `/thread open <name>` opens nothing. It prints a command. Run that command in another terminal.

`open` is chat-only. The CLI has no `ralph thread open`; use `ralph chat --thread <name>`. `/thread open <name>` refuses a merged, parked or open thread. For an open one it says to close that chat, then `/thread switch <name>`. For a parked one it points to `/thread revive <name>`.

To run the thread's chat on another model, add `--model <m>` to either form: `ralph chat --thread <name> --model haiku` or `/thread open <name> --model haiku`. See [Run a thread on another model](#run-a-thread-on-another-model).

A thread has two things: a stable **id** (`t1`, `t2`, …) that ralph allocates and never reuses, and a free-form **name** (1 to 80 characters; spaces and unicode allowed; control/format characters and `main` refused). Names can be reused once a thread is merged or dropped, and `--new` creates a second live thread with the same name. A parked thread keeps its name: with no open thread of that name, `/thread open <name>` and `ralph chat --thread <name>` refuse with the parked message and its revive hint instead of creating one. Commands accept either an id or a name: an exact id always wins, and a name that matches more than one thread in the accepted states is refused with the ids listed. A name that no thread in an accepted state has, but an open or parked thread has, gets the same refusal as its id (`thread <name> is parked; ...` or `thread <name> is not parked.`); two such threads are refused with their ids. In `/thread` commands, quote names with spaces: `/thread open "auth fix"`.

Legacy threads (created before separate ids) keep their folder slug as both id and name; nothing moves on disk. An old binary reading a new `thread.json` ignores `name` and drops it if it rewrites the file, in which case the label falls back to the id. An invalid hand-edited `name` in `thread.json` prints a warning and falls back to the id.

`/thread open` creates the thread folder and `thread.json` (storing `name`, plus `--auto-merge`, `--auto-drop` or `--model` when given). Inside a thread, `/thread open <name>` forks a sibling thread from main, not a nested thread. It opens as it does from main.

The thread starts from main's memory as it was at that moment. This point is the fork point. The thread does not see main messages that come later until you pull them.

## Run a thread on another model

The purpose is to let a thread run a less frontier model, to test whether it is as useful as Opus 5.5 for the main chat. Saving money is a side effect. `ralph usage by model` separates the two.

- Accepted values: `sonnet`, `opus`, `haiku`, or an id that starts with `claude-` or `gemini-`. Anything else is an error; there is no fallback.
- The model is chosen at open or reopen and stored in `thread.json`. A later `--model` replaces it. Without `--model`, the stored one stays.
- The status bar of the thread's chat shows the model alias in a cell after the thread cell (`thread <name> │ haiku`). After its first turn the cell shows the resolved id, for example `claude-haiku-4-5`.
- It is refused while the thread's chat is open. Close that chat first.
- Revive, switch, pull and park keep it.
- Only the thread's chat turns use it. Nap, the merge curator and the tag pass stay on haiku. Main chat is unchanged.

## Return to main

Switch back in the same terminal, or quit the thread chat.

- Type `/thread main` to switch this chat to main. See [Switching threads](#switching-threads).
- Press Ctrl-D at the prompt to quit. Main's chat, if open, stays in its own terminal or Rex block.
- Press Ctrl-C at an empty prompt to quit. With text in the box, Ctrl-C clears the draft instead, in every chat (main too). During a turn, Ctrl-C cancels the turn.
- In a thread with `--auto-merge` or `--auto-drop`, Ctrl-D or Ctrl-C at an empty prompt is a close; see [Auto-merge and auto-drop](#auto-merge-and-auto-drop).
- Type `/thread close` to close the thread, quit ralph and have main ask to merge or drop it; see [Close from inside the thread](#close-from-inside-the-thread).

## Switching threads

Type `/thread switch <name>` to move this chat to another thread in the same terminal. Type `/thread main` to go back to main. Type `/thread surf` to go back to the thread this chat was on before (main included), and run it again to return, like `cd -`. Local chat quits and a new `ralph chat` starts on the target. Over `--connect`, the client attaches to the target session in `ralph serve`.

- `/thread switch <name>` takes one thread name and optional creation flags; `/thread switch main` is refused. `/thread main` and `/thread surf` take no arguments. A bare `/thread <name>` gets the usage refusal. Subcommand words such as `ls` or `drop` are valid thread names: `/thread switch ls` switches to the thread `ls`.
- Tab after `/thread ` completes the subcommands (`main` and `close` only inside a thread; `surf` is always offered). Tab after `/thread ls ` completes `--merged`. Tab after `/thread switch ` completes open threads: the label (quoted if it has spaces) when unique, otherwise the ids. In main, Tab also completes open threads after `pull`, `park`, `drop` and `merge`. `revive` completes no names.
- `/thread switch <name>` refuses an unknown or ambiguous name without creation flags. Add `--auto-merge`, `--auto-drop` or `--model <m>` to create an unknown thread and store those settings as with `/thread open`. Flags are refused for an existing thread.
- The switch is refused when you are already in the target or when the thread is merged or parked. Local chat also refuses when the target chat is open elsewhere. Main counts as a target for local chat: after `/thread open`, `/thread main` from the thread is refused while main's chat is open.
- Local chat refuses the switch while workers or watches run. The message names them. Stop them first. Over `--connect`, `ralph serve` owns workers and watches, so switching works.
- Type the switch during a turn and ralph checks it at once. A refusal prints and the line is dropped. Otherwise ralph prints `queued: runs when the turn ends.` and the switch waits in the queue.
- `/thread surf` keeps per-chat memory of one earlier place (main counts as a thread; closing the chat forgets it). A successful `/thread switch`, `/thread main` or `/thread surf` to another place updates the earlier place; refused switches, switching to the current place and `/thread open` leave it unchanged. After `/thread close` (or a reconnect fallback to main), surf skips the closed or lost thread and goes to the last usable thread before it (or says there is no earlier thread if that was main). With no earlier thread it prints `no earlier thread; /thread switch <name> goes to one.`, stays put and starts no turn. Over `--connect` the client remembers the name as typed, so reusing a merged thread's name surfs to the new thread, and switching by name then by id treats them as two places; local chat remembers ids and has neither limit.
- In a connected prompt pane during a turn, `/thread surf` steers at once (like `/thread switch` and `/thread main`): the footer shows `steered to <name>` (or `no earlier thread; /thread switch <name> goes to one.` without queuing) and a following output pane switches right away, while the top status line keeps naming the busy thread until its turn ends and finishes its reply in that thread. A plain message typed after a mid-turn surf and before that turn ends queues (`QUEUED N` on the top line, no extra row below the draft) for the thread you steered to and runs there once the running turn ends.
- A refused switch, or a failed save, puts the switch line, then the entries queued after it, then any text already in the prompt, back in the prompt. Nothing is lost and the order stays. A typed switch that is refused comes back to the prompt the same way.
- A multi-line entry with extra words after the switch argument (`/thread switch auth\nfix` or `/thread main\nfix`) gets the usage refusal and is not sent; the refusal returns it to the prompt. A line break is whitespace, so `/thread switch\nauth` switches to `auth`.
- ralph saves unsent text to the prompt history first: queued lines and the draft in the prompt. If the save fails, the switch is cancelled. With a signal pending, ralph exits instead.
- Saved schedules stay on disk. They do not fire while you are away.
- The new chat does not keep `--name`. Its session name comes from `[chat] name`, the git root or the cwd; its status bar shows the thread in its own cell and its title reads `<name> · <thread>`.
- If another chat takes the target after the check, or the new chat cannot start, you land at the shell. Start `ralph chat` again.

## List threads

```bash
ralph thread ls
ralph thread ls --merged
```

Inside a chat, type `/thread ls` (or `/thread ls --merged`) for the same list. It works in main's chat and in a thread's chat, takes at most the `--merged` flag and starts no turn. A turn in progress does not block it: `ls`, `open`, `pull`, `park` and `revive` run at once. A mid-turn `pull` puts the new base before the reply still in flight. `merge` waits for the turn. The log rows of these commands are written when the turn ends. Queued `/thread` lines (`switch`, `main`, `merge`, `close`) run alone in the queue, never joined with other lines, in typed order.

By default, `ls` lists only the threads still in play: open, parked, and closed threads awaiting a merge answer. Merged threads are omitted. Pass `--merged` to list the merged threads instead. Dropped threads stay untracked.

The list is a table with one row per thread: `ID` (prefixed with `* ` for the thread you are currently in), `NAME`, `STATE` (`busy` while a turn runs, `attached` while a chat is open on it, `open` when idle, `parked 7d ago`, or `merged 3d ago`), `FORK` (`#<base>`), `CREATED`, `LAST` (the age of the thread's `log.jsonl` file; `-` when the thread has no messages yet), `MSGS`, `WORKERS` and `UNREAD`. Rows sort `busy`, `attached`, `open`, `parked`, then `merged`, each group by name then id. `WORKERS` and `UNREAD` show a dim `-` when they are zero. In a terminal the table uses the same borders and colours as `/workers` (`busy` in the active tone, `attached` in green, idle `open` plain, `parked` in yellow, `merged` dim); piped or with `NO_COLOR` set, it prints as plain markdown pipes. With colour on and a narrow screen, the table drops `LAST`, then `UNREAD`, then `WORKERS`, and below that prints one block per thread (`● * <name> · <state>` for the current thread). Plain output always has all nine columns. A time that does not parse shows a dim `-`. When no matching threads exist, the command prints `no threads in <store>` (`no merged threads in <store>` with `--merged`), with the store path that it read; inside a chat it prints `no threads` (`no merged threads` with `--merged`). It is safe while a thread chat is open.

## Pull main's new messages

```bash
ralph thread pull <name>
```

This moves the fork point of the thread to the end of main. The next `ralph chat --thread <name>` starts with the newer main messages. The thread's own messages do not change.

- Close the thread chat first. Pull refuses while the chat is open.
- In main's chat, type `/thread pull <name>` for the same result. It runs in main's chat only, makes no model call and does not leave the chat. In a thread's chat it refuses with `Run /thread main, then /thread pull <name>.`; the thread's own chat holds its claim, so it cannot pull itself.
- Every `/thread` line is a command. A line with the wrong shape (no subcommand, a missing or extra name, a bad name, an unknown flag) prints the usage and returns to the prompt; it is not sent to the model. `/threads`, `/pull`, `/park`, `/merge` and `/main` no longer exist: typed alone they go to the model as a normal message.
- Pull accepts open threads only. It refuses a parked thread; revive it first.
- Pull prints `already at main's end` and changes nothing when the thread is up to date.

## Auto-merge and auto-drop

```text
/thread open <name> --auto-merge
/thread open <name> --auto-drop
```

The flag asks main to finish the thread for you once you close it. The two flags are mutually exclusive. The same flag twice, or both, is a usage error. There is no `ralph chat --thread` flag.

- `/thread open` in main writes the choice to `thread.json` (`auto`) before the new block starts. It survives restarts. A `thread.json` without it still loads.
- Opening an existing thread with a flag replaces the stored choice. Opening it without a flag leaves the choice as it is. Merged, parked and in-use threads are refused as before.
- A close is Ctrl-D, or Ctrl-C at an empty idle prompt, in the thread chat, or [`/thread close`](#close-from-inside-the-thread). A turn in progress is not a close: Ctrl-C there cancels the turn.
- SIGTERM, SIGHUP, a crash, a kill and `ralph chat --thread <name> history` never trigger anything. Leaving the thread with `/thread switch` or `/thread main` sets only the mark: no report.
- On a close the thread chat sets `closed` in `thread.json` and posts a `thread-closed` report (worker `thread:<name>`) to main's inbox. If main is not running, it waits on disk until main next opens. This report is new. It is not one of the merge reports that GUZ-1620 removed: those repeated a merge that had worked; this one announces a decision that is pending.
- Main, not a thread chat, shows the notice in the prompt footer while a closed auto thread is pending: `<name> (<id>) closed · Enter to merge or keep it` (`... drop or keep it` for `--auto-drop`). With several: `N threads closed · <first notice>`. Main scans at start and on an empty Enter at the idle prompt. The prompt never leaves its wait by itself.
- The scan takes the thread-closed reports out of the inbox. They never become a model turn.
- `/hold` never wakes on or consumes a thread-closed report (`first_match` skips it). When main leaves `/hold` by Ctrl-Q, Ctrl-C, Ctrl-D or a wake, a pending close prints once as a dim line, the same text as the footer; a name that settles and closes again prints again.
- Then ralph itself asks `merge <name> (<id>) into main? 1 curator call, up to 3 [y/n]` or `drop <name> (<id>)? [y/n]`, with no model turn. A thread with no name shows its id once. Only `y` or `yes` counts. An empty line asks again. `n`, other text and a closed input all mean no. A notice that arrives during the question prints above it.
- Yes on merge runs the same path as `/thread merge <name>`, with no second confirm. It is the only paid call: one digest call, up to 3 attempts. Yes on drop drops the thread with no second confirm.
- No, a closed input, an invalid answer or a refusal (saved records, workers, a lock held, a rejected digest) keeps the thread and its content and clears the mark. `auto` stays. No prints `kept <name> (<id>)`. A refusal prints `merge of <name> (<id>) refused: <reason>` and `retry: ralph thread merge <id>` (`drop` for drop). A refusal also writes `refused` `{reason}` to `thread.json`, for merge and drop, and clears `closed`. A reopen, a later no, or a new refusal replaces it. A refused `--auto-merge` thread shows in main's stage (see [slash commands: /stage](../slash-commands.md#stage)). An older binary ignores `refused` and drops it on its next rewrite of the file.

### Close from inside the thread

```text
/thread close
/thread close --merge
/thread close --drop
```

Type it in a thread's chat. It works in every thread, also one opened with no flag. It stores the choice as `auto` in `thread.json`, closes the thread and quits ralph. The rest is the close described above: the `closed` mark, the report, and main's footer and `[y/n]` question.

- `--merge` or `--drop` replaces the stored choice. With no flag the stored choice stays; with nothing stored it is merge.
- Give one flag at most. Both flags, a repeated flag, a name or another word prints the usage.
- In main's chat it is refused with a usage hint. Over `--connect` it runs a two-frame close: the client prints `merge <label> (<id>) into main? 1 curator call, up to 3 [y/n]` (`drop <label> (<id>)? [y/n]` for drop), sends the answer, and serve runs the settlement. Ctrl-D still detaches and closes nothing. A serve close marks the thread and posts no report.
- While the thread has a live worker it is refused with the `/thread drop` line: `thread <name> has workers (<ids>); close them from thread <name>'s chat first.` An idle worker is live, and so is a live worker of another chat in this thread. An exited worker does not block. The chat stays, nothing is saved or written, and the line returns to the prompt. The check is needed because a chat exit stops its headless workers, so main's later merge or drop check would not see them.
- Ctrl-D and Ctrl-C quit have no such check. Watches and schedules do not block a close.
- It makes no model call, asks no question and writes no log row.
- During a turn it waits in the queue and runs when the turn ends.
- Unsent text (queued lines and the draft) is saved to the prompt history first. If that save fails, the close is cancelled and the chat stays; with a signal pending, ralph exits instead. If `thread.json` cannot be read or written, the chat stays and the line returns to the prompt.

## Finish a thread: merge

Merge writes the result of a thread to main's log as one row. Main reads it on its next turn. No inbox report is queued and no alert is raised. A close of an auto thread is the one report that exists; see [Auto-merge and auto-drop](#auto-merge-and-auto-drop). The thread becomes read-only.

Squash merge:

```bash
ralph thread merge <name>
```

- In main's chat, type `/thread merge <name>`. It first checks the cheap refusals (unknown or merged thread, running workers or saved records, an open chat: `merge_precheck`) and prints them with no question. Then it asks `merge <name> (<id>) into main? 1 curator call, up to 3 [y/n]`, because it makes a paid call. Any answer other than `y`, `yes`, `n` or `no` asks again; `n` or `no` cancels with `merge cancelled.` and the queued lines go on as usual. Ctrl-C, a closed input or a signal aborts instead: it prints `merge aborted; the command stays in the prompt.` and puts `/thread merge <name>` and the rest of the queue back in the prompt, with nothing sent. After `y` it reads the running workers again, so a worker that started during the question is refused. It then prints `merging <name> (<id>)…` and runs in the foreground, so the prompt returns when it ends. It does not leave the chat. In a thread's chat it refuses with `Run /thread main, then /thread merge <name>.`; the other refusals of the shell command, such as a failed digest, still apply after the answer.
- It makes one paid call to the `[nap]` curator (default Claude `haiku`), and up to 3 if the model's digest is refused. The model writes a digest from a 200-line view of the thread.
- The digest is at most 2048 bytes and cites thread message ids as `#<name>:<id>`. ralph tries at most 3 times in total; each retry tells the model why the last digest was refused. A refused merge, or a digest that fails 3 times, changes nothing. The CLI appends the digest to main's log as one row (`/thread merge <name>` plus `Result:` and the printed text), like the chat command. If that append fails, ralph warns and the thread stays merged; `thread.json` holds the digest.
- A CLI merge run while main's chat is mid-turn writes a log row that the live `claude` process skips until a respawn, because the turn sets `seen_len` to `log_len()` after the reply and that count already includes the CLI row.

View merge:

```bash
ralph thread merge <name> --view
```

- It makes no model call.
- It posts the thread's own memory view, at most 100 lines and 64 KB, with a header line. It is not a git rebase; to bring main into a thread, use `pull`. No git command runs and no branch changes.
- It refuses a thread with no messages. It refuses a block over 64 KB. Use the squash merge for these.
- In main's chat, type `/thread merge <name> --view` for the same result. It asks no confirmation and makes no model call. It runs in main's chat only and does not leave the chat. In a thread's chat it refuses with `Run /thread main, then /thread merge <name>.` The flag text is the `VIEW_FLAG` constant in `crates/core/src/chat_thread_cmd.rs`.

Use the squash merge when you want a short digest. Use `--view` when you want main to see the memory view and you want no cost. `--rebase` is the old name of `--view`. It still works and is hidden from help. The view reaches main the same way as a digest: one log row, no inbox report.

Merge refuses while a worker of the thread runs or while the thread has saved watches or schedules. Close or stop them from the thread's chat first.

## After a merge

A merged thread is read-only. You cannot open it, drop it or merge it again. Its memory stays readable:

- `ralph chat --thread <name> history ...` reads it. See [slash commands: memory](../slash-commands.md#memory).
- Main's tools resolve ids such as `#<name>:5`. The digest in main's log cites these ids.

## Park and revive

```bash
ralph thread park <name>
ralph thread revive <name>
```

Park stops a thread from opening. Its saved watches and schedules wait. They keep their records. Revive allows the thread to open again. Overdue schedules then fire late.

- Park refuses an open chat, running workers, a merged thread and a thread that is already parked.
- Revive refuses a thread that is not parked.
- In main's chat, type `/thread park <name>` to park. It prints `parked thread <label>; `ralph thread revive <id>` opens it again`, the same text as the shell command (`parked_message`), makes no model call and does not leave the chat. It refuses in a thread's chat with `Run /thread main, then /thread park <name>.`
- In main's chat, type `/thread revive <name>` to revive. It prints `revived thread <label>` (`revived_message`), makes no model call and does not leave the chat. It refuses in a thread's chat with `Run /thread main, then /thread revive <name>.`
- In thread messages, `<label>` is the thread's label, or its id when it has none. Commands to type keep the id, because labels can repeat.
- `history` still reads a parked thread, and `drop` works on it. `pull` and `merge` refuse it; revive it first.

## Drop a thread

```bash
ralph thread drop <name>
```

Drop deletes the thread folder. It cannot be undone. It also deletes the saved watches and schedules of the thread, and it prints their count. It leaves one line (name, fork point, creation and drop time) in `<store>/threads/dropped.jsonl`, so [`ralph thread log`](#thread-log) can still draw the thread. No thread content is kept.

Drop refuses an open chat. It refuses while the thread lists any worker, exited ones included; close each one from the thread's chat. It refuses a merged thread, because a merged thread is read-only. It does not refuse saved watches or schedules.

In main's chat, type `/thread drop <name>`. During a turn it is refused, because no y/n can be asked then; run it at the prompt. It checks the refusals first (unknown or merged thread, any listed worker, an open chat: `drop_precheck`) and prints them with no question. Then it asks `Drop thread <name>? This deletes its folder and cannot be undone. [y/n]`; `n` or `no` cancels with `drop cancelled.` and the queued lines go on. Ctrl-C or a closed input aborts: it prints `drop aborted; the command stays in the prompt.` and puts the command and the rest of the queue back in the prompt. After `y` it reads the listed workers again, then deletes with the same `drop_thread` as the shell command and prints its text. It makes no model call and does not leave the chat. In a thread's chat it refuses with `Run /thread main, then /thread drop <name>.`

## Thread log

```bash
ralph thread log [--store <DIR>]
```

Log draws main and its threads as a unicode graph, newest on top, with no model call and no cost. Main is the trunk with `#N` row ids: its last row (marked `main`), each fork point, each merge landing and `#0`. A fork at the end of main shows its `#N` without the `main` mark; an empty main is a bare `●`. Each thread is a column that branches off at its fork point. Threads sort by fork point, then name.

| Mark | Thread |
|------|--------|
| `○ <name>  open` | open thread (default colour) |
| `○ <name>  parked` | parked thread (yellow) |
| `<name>  merged -> #N` | merged thread; the column joins main at row `#N` (green) |
| `<name>  merged, landing unknown` | merged thread whose landing row was not recorded (green) |
| `✕ <name>  dropped` | dropped thread, drawn at its old fork point (red) |

The landing id `#N` is the main row that holds the merge digest. A merge records it when `ralph thread merge` or `/thread merge` appends that row.

On a terminal, colour is on unless `NO_COLOR` is set, and each line fits the terminal width: labels shorten and names end in `…`. Piped or with `NO_COLOR`, the output has no colour and no width limit.

Limits:

- Only threads forked from main are drawn: the folders under `<store>/threads/`. A fork made inside a thread (`--store` on a thread folder) is not shown.
- A thread dropped before this feature is gone for good; it leaves no line.
- Park and revive history is not kept. Only the current state shows.
- A thread merged before this feature shows `merged, landing unknown`.

The web [Threads screen](ralph-web.md#threads-screen) shows the same threads as a table, read-only.

## Example

```bash
ralph chat --thread auth       # work on the auth topic, then quit with Ctrl-D
ralph thread ls                # NAME | STATE | FORK | CREATED | ACTIVE | MSGS | ...
ralph thread pull auth         # take main's newer messages
ralph chat --thread auth       # continue with the new view
ralph thread merge auth        # curator digest (1-3 calls); goes to main's log
ralph chat history zoom auth:0 # the merged thread is still readable
```

## What the model sees

`/thread pull`, `park`, `revive`, `drop` and `merge`, refused or not, and `/thread open <name>` add the typed line and the printed result to the log of the chat where you typed them. They are never added to the thread's log. The model sees them before its next message. `/thread ls` and `/thread close` are not recorded.

## Refusals

Each message is quoted in its stable part. `<name>` is the thread. The checks are in `crates/core/src/chat_thread.rs` unless the table says otherwise.

| Refusal (start of message) | Cause | Fix |
| --- | --- | --- |
| `store <path> is in use` | `ralph chat --thread <name>` found a chat that has the store open (`crates/core/src/chat_memory/claim.rs`). | Quit the other chat. |
| `thread <name> is in use` | `pull`, `/thread pull`, `drop`, `/thread drop`, `park`, `/thread park`, `revive`, `/thread revive`, `merge`, `/thread merge` or `/thread open` found an open chat of the thread (`crates/ralph/src/chat/thread.rs`). | Quit the thread chat. |
| `thread <name> has workers` | `drop` or `/thread drop` found a listed worker or the running owner of another chat (`guard_check`); an exited headless worker counts. | Close the workers from the thread's chat. |
| `thread <name> has running workers` | `park`, `/thread park`, `merge` or `/thread merge` found a running worker, one of another chat included (`guard_check`); a headless worker whose process exited does not count. | Close the workers from the thread's chat. |
| `thread <name> has N saved watch` | `merge` found a saved watch or schedule (`guard_check`). | Stop it from the thread's chat. |
| `thread <name> is merged into main` | You opened, forked, dropped, parked, revived, pulled or merged a merged thread (`merged_check`). | None. Read it with `history`. |
| `thread <name> is parked` | You opened, forked or parked a parked thread (`open_check`). | Run `ralph thread revive <name>`. |
| `thread <name> is not parked` | `revive` found a thread that is not parked. | None. |
| `/thread pull runs in main's chat.` (also `park`, `revive`, `drop`, `merge`) | You typed one of those `/thread` subcommands in a thread's chat (`op_refusal` in `crates/core/src/chat_thread_cmd.rs`). | Run `/thread main`, then the same command with the name. |
| `/thread close runs in a thread's chat.` | You typed `/thread close` in main's chat (`CLOSE_IN_MAIN` in `crates/core/src/chat_thread_cmd.rs`). | Run `/thread merge <name>` or `/thread drop <name>`. |
| `no thread <name>` | The name or id is unknown. | Run `ralph thread ls`. |
| `<N> threads are named '<name>': <ids>. Use the id.` | More than one thread in the accepted states has that name, or none there and more than one open or parked thread has it (`FindError::Ambiguous` in `crates/core/src/chat_thread_id.rs`). | Re-run with one of the listed ids. |
| `quote a name with spaces: /thread <subcommand> "<name>"` | Unquoted spaces in a `/thread` command (`crates/core/src/chat_thread_cmd.rs`). | Wrap the name in double quotes. |
| `#N is after this thread's fork point` | A thread read a main id newer than its fork point. | Run `ralph thread pull <name>`, then reopen the chat. |

See also: [CLI reference](../cli-reference.md), [Slash commands](../slash-commands.md#thread).
