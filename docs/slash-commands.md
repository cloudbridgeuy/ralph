# Slash commands

Generated from the `/help` table by `cargo xtask docs`. Edit the table, not this page.

## The /help screen

```text
Talk to workers
  /inbox        send unread worker reports to the model, e.g. /inbox list
  /hold         wait for a report, then start a turn, e.g. /hold w1
  /nudge        ask a worker for one line of progress, e.g. /nudge w1
  @<id> <text>  send text to a worker as written, e.g. @w1 rebase first
  /answer       answer a worker's permission request, e.g. /answer w1 per_1 once

Run and check work
  /watch     run a command, report when it ends, e.g. /watch start make -- fix
  /schedule  list or cancel scheduled tasks, e.g. /schedule cancel 3
  /diff      what a chat turn or a worker changed, e.g. /diff last 3
  /tour      write, find or replay a code tour, e.g. /tour worker w1
  /workers   list workers, one in detail, or costs, e.g. /workers costs
  /open      open a worker checkout in your editor, e.g. /open w1
  /send-it   plan a run, then let it go unattended, e.g. /send-it go
  /stage     what needs you and what runs, e.g. /stage add owed tests

Threads
  /thread  open, switch, merge or drop threads, e.g. /thread open spike

Memory
  /read    print chat memory messages, e.g. /read 16-40
  /zoom    open one chat memory node, e.g. /zoom 4-7
  /recall  find raw messages by regex, e.g. /recall timeout
  /search  rank messages by words, e.g. /search GUZ-709
  /rules   list the messages tagged rule, e.g. /rules

Look and settings
  /help      this screen, or one topic, e.g. /help keys
  /web       open the root store view, e.g. /web
  /config    the settings this chat resolved, e.g. /config
  /view      render a markdown file, e.g. /view plan.md
  /rerender  print a reply again, e.g. /rerender 2
  /mute      silence inbox alerts, e.g. /mute 30m
  /info      the prompt pane pair and output pane, e.g. /info

/web: login link; /web --tailscale: add Tailscale; /web --lan: list IPs; /web
--lan <IP>: add LAN, plaintext HTTP that exposes token, cookie and store data.

Topics: /help <command>, keys, cells, status, images, config, spec, serve
```

## Talk to workers

| Command | What it does | Example |
| --- | --- | --- |
| `/inbox` | send unread worker reports to the model | `/inbox list` |
| `/hold` | wait for a report, then start a turn | `/hold w1` |
| `/nudge` | ask a worker for one line of progress | `/nudge w1` |
| `@<id> <text>` | send text to a worker as written | `@w1 rebase first` |
| `/answer` | answer a worker's permission request | `/answer w1 per_1 once` |

## Run and check work

| Command | What it does | Example |
| --- | --- | --- |
| `/watch` | run a command, report when it ends | `/watch start make -- fix` |
| `/schedule` | list or cancel scheduled tasks | `/schedule cancel 3` |
| `/diff` | what a chat turn or a worker changed | `/diff last 3` |
| `/tour` | write, find or replay a code tour | `/tour worker w1` |
| `/workers` | list workers, one in detail, or costs | `/workers costs` |
| `/open` | open a worker checkout in your editor | `/open w1` |
| `/send-it` | plan a run, then let it go unattended | `/send-it go` |
| `/stage` | what needs you and what runs | `/stage add owed tests` |

## Threads

| Command | What it does | Example |
| --- | --- | --- |
| `/thread` | open, switch, merge or drop threads | `/thread open spike` |

## Memory

| Command | What it does | Example |
| --- | --- | --- |
| `/read` | print chat memory messages | `/read 16-40` |
| `/zoom` | open one chat memory node | `/zoom 4-7` |
| `/recall` | find raw messages by regex | `/recall timeout` |
| `/search` | rank messages by words | `/search GUZ-709` |
| `/rules` | list the messages tagged rule | `/rules` |

## Look and settings

| Command | What it does | Example |
| --- | --- | --- |
| `/help` | this screen, or one topic | `/help keys` |
| `/web` | open the root store view | `/web` |
| `/config` | the settings this chat resolved | `/config` |
| `/view` | render a markdown file | `/view plan.md` |
| `/rerender` | print a reply again | `/rerender 2` |
| `/mute` | silence inbox alerts | `/mute 30m` |
| `/info` | the prompt pane pair and output pane | `/info` |

## Forms

### `/help`

- `/help`: print this help; starts no turn
- `//<command>`: send the line to the model with one / removed, when the name is a ralph command or close to one; other lines that start with // go as typed; without the second / ralph refuses a mistyped command or help topic: it starts no turn, names the nearest match and puts the corrected line in the prompt, or your own line when several match; a configured skill name and a name close to no command go to the model

### `/web`

- `/web`: /web prints a login link for the root store on 127.0.0.1. /web --tailscale adds Tailscale. /web --lan lists private IPv4 addresses without binding. /web --lan &lt;IP&gt; adds that IP; --tailscale can be combined. /web stop stops the view. LAN HTTP is plaintext and exposes the token, cookie and store data. The view survives thread switches until /web stop, root store change or client exit. No browser opens.

### `/inbox`

- `/inbox`: send every unread worker report to the model, oldest first, in one turn
- `/inbox next | N`: send only report N, its position in /inbox list: oldest first, from 1; next is 1; later positions move up after a send or a drop
- `/inbox list`: list the unread reports with their positions; starts no turn
- `/inbox list --all`: list every unread report and the last 50 that left the queue, newest first, with id and state; starts no turn
- `/inbox peek N`: print report N; removes nothing
- `/inbox peek --all <id>`: print the report with that id from /inbox list --all; removes nothing
- `/inbox drop N`: remove report N without sending it
- `/inbox drop --all`: confirm removal of all unread reports, including questions and blocked workers, without sending them. Keeps reports awaiting a thread merge or drop decision

### `/watch`

- `/watch start [--persistent] <cmd> -- <follow-up>`: run <cmd> with sh -c as watch:wN (the lowest free N); the input splits at the last ` -- ` and both parts are required; when <cmd> exits, times out ([chat] watch_timeout_secs, default 1 hour) or is stopped, one report from watch:wN goes to the inbox with the exit code, the last 50 lines of output and the follow-up; it starts a turn only through /inbox or /hold; closing the chat kills every watch and posts nothing
- `/watch start --persistent ...`: save the watch so it runs again with its time left when ralph chat restarts; only /watch stop (or the model's watch_stop) removes it
- `/watch list`: list the active watches and their time left
- `/watch stop <id>`: kill the watch and post its stopped report; <id> is w1 or watch:w1; also removes a persistent one
- `model tools watch_list, watch_stop`: the model lists watches (queued, running or saved) with watch_list; with watch_stop it stops ids or all, like /watch stop, only when your latest message asks; all skips schedule: and /send-it check watches and names them

### `/schedule`

- `/schedule [list]`: list the scheduled tasks: id, state, time, time left, command; a repeating task shows its repeat after the time left; starts no turn
- `/schedule cancel <id>`: remove a task, and stop its watch if it runs; for a repeating task it stops all further runs; /schedule creates nothing: the model proposes tasks and you arm each at a y/n prompt
- `model tool schedule, every`: the model can propose a repeating task with every: <dur> or daily HH:MM; at least 10 min for a command, 60 min for a worker; at most 5 repeating tasks; you approve it once and that covers every run; a run missed while the chat was off fires once, late, with no catch-up

### `/diff`

- `/diff [last N]`: the newest N finished chat turns combined; N defaults to 1; ralph keeps the last 20 turns
- `/diff ago N`: only the one chat turn N back; ago 1 is the same as last 1
- `/diff worker <id>`: a worker's changes from its spawn to its last turn snapshot, not the live tree
- `/diff worker <id> last N | ago N`: the same windows over the worker's turns
- `/diff now`: the working tree against the index
- `/diff ... <git diff args>`: words that are not now, last N, ago N or worker <id> go to git diff: /diff turn 3 passes turn 3 to git

### `/tour`

- `/tour worker <id>`: write and play a checked code tour of the worker snapshots in Neovim 0.12 or newer inside Rex; one configured writer call may cost money, with writer, model and known usage shown in chat; missing or unsafe plan continues with a notice; tests are unknown without verified logs; queues separately until idle; refuses snapshots with an unknown base; over --connect, serve writes the tour and your machine plays it; use /diff worker <id> if unavailable
- `/tour list`: show titles, descriptions and reopen commands across projects on this machine, newest first
- `/tour list <worker>`: show one worker’s saved tours, even after it closes. Tab completes saved worker IDs
- `/tour search <words>`: find every word in the title, description or worker ID, ignoring case and order. Lists and searches are free and stay in this terminal, even over --connect
- `/tour open <id>`: replay a saved story and its captured code in Rex and Neovim without a worker or another writer call
- `/tour delete <id> --yes`: permanently remove this local copy of the story and source code

### `/workers`

- `/workers`: list live workers: id, harness, state, report (the worker's status and its age when newer than its last report, else the last report), head, +/-, behind; BEHIND counts against local origin/<base>, stale until a fetch; the model gets the same report from its `workers` tool, one line each, instead of inspecting processes; no turn
- `/workers <id>`: one worker in detail with its status and last 5 reports
- `/workers costs`: all-time token totals by harness and model from the global usage record, closed workers included; main is the chat process with its keepalive pings, nap the memory summaries; RUNS counts chat processes, naps or worker sessions; USD is n/a where no price is recorded and the total ends in + when part is unknown; no turn
- `/workers costs [harness|model|role|ticket] [today|7d|all]`: the same totals by harness, harness and model, role or ticket, for today (local midnight), the last 7 days or all time; ticket joins worker rows to their spawn in this store's workers log, other rows are unknown; a cursor worker with no usage row shows unknown, never 0; USD reads reported (from the harness), ~ (estimate from list prices), n/a (no price) or ends in + (part unknown); no turn

### `/open`

- `/open <worker>`: open a live worker checkout in your editor. Waits for the current turn. Local chat only

### `/hold`

- `/hold [<target> ...]`: wait with no prompt; the model suggests it when the next step is waiting and no decision waits on the person, a target is a worker id, watch:<name> or schedule:<id>; with no target any report ends the hold, with several the first report from any of them does; typed with several targets it holds only when every target is listed, otherwise it is a normal message; one unknown target still arms the hold; when it suggests exactly /hold, /hold <target> or /hold <t1> <t2> with every target listed (a bare /hold needs one), ralph enters it at once unless chat.auto_hold is false; the first matching inbox report starts a turn, once; a watch needs the watch: prefix (/hold ci does not match watch:ci); a scheduled task reports as schedule:<id> and its worker as sched-<id>, and schedule:<id> matches both; Tab completes from workers, watches and pending and running schedules; Ctrl-Q or Ctrl-D leaves

### `/nudge`

- `/nudge [<id> [text]]`: send a worker a request for one line of progress with no model turn, then print what the worker did with it (busy, reported, taken, not started, no reaction after Ns); [text] replaces the default request; with no id it nudges the only running worker, or lists the running ids when there are several; refused while the worker waits on a permission request; while a turn runs it waits in the queue; Tab completes worker ids

### `@<id> <text>`

- `@<id> <text>`: send <text> to worker <id> as written, with no model turn and no cost; @@ sends a normal message to the model that starts with one @; while a turn runs it waits in the queue

### `/send-it`

- `/send-it <instructions>`: propose a run plan: the model restates the instructions as numbered steps, each with an exit criterion, plus the allowed actions, grants and caps, and stores it; ralph shows the plan and its hash; refused while an approved run is active; bare /send-it prints the usage and default caps ([chat] send_it_max_turns, send_it_max_usd)
- `/send-it status`: show the stored plan, its hash and whether it is approved; starts no turn
- `/send-it edit`: open the plan in the editor; any edit clears the approval; starts no turn
- `/send-it go`: approve the plan whose hash is on screen and run it unattended; counts only when typed at the prompt; the run stops at a cap, a failure, a decision for you, a plan change, a tool the plan does not allow, or when you take over
- `/send-it off`: delete the plan and its approval; during a run it also stops the run; starts no turn
- `/send-it save <name> [<ticket>]`: save the stored plan, approved or not, as template <name> (letters, digits and dashes); <ticket> becomes {ticket}; without it the plan is saved as is; an existing name is replaced; starts no turn
- `/send-it templates`: list the saved templates; starts no turn
- `/send-it <ticket> <name>`: fill template <name> with <ticket> and store it as the plan, not approved; only an exact template name counts, other text is instructions; refused while an approved run is active; starts no turn

### `/stage`

- `/stage`: print the stage as a view for you: what needs you, the open items and what runs (workers, watches, schedule, inbox); starts no turn
- `/stage raw`: print the exact stage text the model gets with your turn; starts no turn
- `/stage add <decision|owed|followup> <text>`: add an item as you; the model sees it in its catch-up; starts no turn
- `/stage done <id>`: close item <id> (s4); the model sees it in its catch-up; starts no turn
- `/stage edit <id> <text>`: replace the text of item <id>; the model sees it in its catch-up; starts no turn

### `/thread`

- `/thread ls [--merged]`: list active threads (open, parked, and closed awaiting a merge answer; merged threads omitted) with live state (busy, attached, open, parked), current thread *, last message age, fork point, message count, running workers and unread reports, like ralph thread ls; --merged lists the merged threads instead; works in main's chat and in a thread's chat; starts no turn
- `/thread open <name> [--new] [--auto-merge|--auto-drop] [--model <m>]`: open thread <name> in a new Rex block next to this chat, on this chat's store; --new creates a new thread even if an open thread already has that name; from a thread's chat it forks a sibling from main; refused when the thread is merged, parked or already open (use /thread switch <name> to move this chat instead); outside Rex it prints the command to run instead; --auto-merge or --auto-drop (one at most) stores the choice on the thread; --model <m> (sonnet, opus, haiku or claude-*) sets the model its chat runs on, kept for later opens; when its chat is closed, main asks to merge or drop it; with no model call; while a turn runs it runs at once
- `/thread switch <name> [--auto-merge|--auto-drop] [--model <m>]`: switch this chat to thread <name> in the same terminal; an unknown name requires creation flags, which are stored as with /thread open; flags are refused for an existing thread; refused when the thread is merged or parked; local chat restarts on the target and refuses when it is open elsewhere or while workers or watches run; over --connect, ralph serve owns workers and watches, so switching works; scheduled tasks stay saved and do not fire while you are away; while a turn runs it is checked at once, then waits in the queue
- `/thread main`: switch this chat to main in the same terminal; takes no other arguments; refused in main and under the same limits as /thread switch
- `/thread surf`: go back to the thread this chat was on before, main included; run it again to return; same limits as /thread switch; with no earlier thread it says so and stays
- `/thread close [--merge|--drop]`: close this thread's chat and quit ralph, so main asks to merge or drop it; --merge or --drop (one at most) replaces the stored choice; with no flag the stored choice is kept, else merge; a thread's chat only (in main use /thread merge <name> or /thread drop <name>); over --connect the client stays open, goes back to main and asks itself; no model call; while a turn runs it waits in the queue
- `/thread pull <name>`: move thread <name>'s fork point to the end of main, like ralph thread pull; main's chat only, with no model call; refused when the thread's own chat is open, when the thread is merged, parked or unknown, and inside a thread's chat (run /thread main first); the next ralph chat --thread <name> starts with the newer main messages; while a turn runs it runs at once and the new base comes before the reply in flight
- `/thread park <name>`: park thread <name> so it does not open, like ralph thread park; main's chat only, with no model call; refused when the thread's own chat is open, when it has running workers, when it is merged, parked or unknown, and inside a thread's chat (run /thread main first); the thread's saved watches and schedules wait; /thread revive <name> opens it again; while a turn runs it runs at once
- `/thread revive <name>`: open parked thread <name> again, like ralph thread revive; main's chat only, with no model call; refused when the thread is not parked, merged or unknown, and inside a thread's chat (run /thread main first); while a turn runs it runs at once
- `/thread drop <name>`: delete thread <name>'s folder, like ralph thread drop; asks y/n first because it cannot be undone, and Ctrl-C or a closed input aborts; main's chat only, with no model call; refused when the thread's own chat is open, while it has any worker listed (exited ones included), when it is merged or unknown, and inside a thread's chat (run /thread main first); saved watches and schedules of the thread go with it; while a turn runs it is refused; run it at the prompt
- `/thread merge <name>`: squash thread <name> into a digest in main's log (one row, no inbox report) and make the thread read-only, like ralph thread merge; asks y/n first because it makes one paid curator call, up to 3 if the digest is refused; runs in the foreground, so the prompt returns when it ends; main's chat only; refused when the thread's own chat is open, when it has running workers or saved watches or schedules, when it is merged, parked or unknown, and inside a thread's chat (run /thread main first); while a turn runs it waits in the queue
- `/thread merge <name> --view`: post thread <name>'s memory view (at most 100 lines and 64 KB) to main's log (one row, no inbox report) and make the thread read-only; no model call and no confirmation; refused for a thread with no messages, plus the /thread merge <name> refusals

### `/config`

- `/config`: the config this chat resolved at start: warnings, source files and paths, set RALPH_* and editor or color variables, start flags, and every merged key with its source (default, global, store, env or flag); notes config files changed on disk since start; starts no turn

### `/view`

- `/view [--inline] <file.md>`: print a local markdown file with the chat renderer; [chat] view = "rex-pane" or "rex-float" opens it in a new Rex block or a floating Rex panel instead, and --inline (before or after the path) prints it here whatever that is set to; relative image paths resolve from the file's directory and draw inline where the terminal shows images; mermaid blocks draw as pictures where the terminal shows images and the text stays readable, else as text diagrams; refuses a missing file, a directory, a file that is not .md or .markdown, and a file over 2 MB; Tab completes the path from directories and .md or .markdown files; starts no turn

### `/rerender`

- `/rerender [N]`: print the Nth-last assistant reply again from its stored markdown, with the chat renderer at the current terminal width and [chat] wrap_width; N is 1 or more and defaults to 1, the last reply; counts only assistant replies; directive tags and their text are left out; replies saved by older ralph versions reprint code, diff and mermaid blocks as plain text, and replies saved by this version redraw them as in /view; relative image paths resolve from the directory the chat was started in; works in main and in threads; starts no turn, calls no model and adds nothing to the log; refuses a chat with no reply and an N past the first reply

### `/answer`

- `/answer <worker> <request> <option>`: answer a blocked worker permission request with one of the options in its blocked notice; all three words are required; served only over --connect; starts no turn

### `/read`

- `/read <id> [raw|summary] [--cursor <c>]`: print chat memory messages in order: an index like 5 or a range like 16-40; summary shows the leaf summary of each long message; a long range ends with `next cursor:`, pass it as --cursor with the same id and mode for the next page; the same text as the model's read tool; starts no turn

### `/zoom`

- `/zoom <id>`: open one chat memory node: a block id like 4-7 shows its two halves, an index like 5 the raw message; the same text as the model's zoom tool; starts no turn

### `/recall`

- `/recall <regex>`: list the raw messages that match the case-insensitive regex, newest first, at most 50; the rest of the line is the pattern; the same text as the model's recall tool; starts no turn

### `/search`

- `/search <words> [--cursor <c>]`: rank the raw messages by bare words, "quoted phrases" and identifiers such as GUZ-709; more hits end with `next cursor:`, pass it as --cursor with the same words; the same text as the model's search tool, without its role, date and limit filters; starts no turn

### `/rules`

- `/rules [--cursor <c>]`: list the entries the tagging pass labelled rule, newest first, with ids and dates; the same text as search with tag rule; tags exist only for messages written after tagging began, older messages are not listed; lists this chat's own scope, in a thread use `ralph chat history search --tag rule --in main` for main-era rules; more hits end with `next cursor:`, pass it as --cursor; starts no turn

### `/mute`

- `/mute [sound] [<duration> | until HH:MM]`: silence inbox alerts: sound and notification, or with sound only the sound; no end, a duration like 30m or 2h, or until a local time; never turns on an alert that config or a flag turned off; one mute.json in the root store serves main, its threads, --connect chats and `ralph mute`, and a running chat sees a change on its next poll; starts no turn
- `/mute status`: print the mute and whether sound and notification are on
- `/unmute`: end the mute; starts no turn

### `/info`

- `/info`: in the prompt pane of ralph chat --connect --prompt: print the pair id, the command that opens an output pane on it, whether an output pane is attached and the thread; other chats say it runs only there; starts no turn

## Help topics

`/help <command>` or `/help <topic>`, where a topic is `keys`, `cells`, `status`, `images`, `config`, `spec`, `serve`.
