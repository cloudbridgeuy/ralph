# Status bar

Generated from the `/help` table by `cargo xtask docs`. Edit the table, not this page.

`/help status` prints these tables in the chat.

## Status bar, left to right

| Field | What it shows |
| --- | --- |
| mode block | HOLD, NAP, INBOX, WORK or IDLE (below) |
| name | the chat session name |
| thread \<name> | the thread this chat is |
| model | the model: its alias at start, the resolved id after a turn |
| turn running · QUEUED N | only in the queue editor: turn state and queued entries; HELD N after a back-out; short forms running · QN, ▶ QN, done · QN, ✓ QN |
| from \<source> | only during /hold: the source it waits for, or anyone |
| 📬 N unread | worker reports waiting; /inbox sends them |
| workers | each worker and its state |
| watch \<id> \<left> | running watches and their time left |
| sched \<id> \<HH:MM> | armed scheduled tasks: the one task and its time, N scheduled, or SN |
| stage N | open stage items the model tracks; /stage prints them |
| muted until HH:MM | inbox alerts muted by /mute or ralph mute; sound off when only the sound is |
| process cell | the live claude process (below) |
| $4.12 (+0.31) | session total over the claude processes since this chat started; the delta is the last turn's cost; nap cost is not included |

## Mode block (first match wins)

| Mode | When |
| --- | --- |
| HOLD | /hold waits for a matching inbox report |
| NAP | a nap compresses the memory tree |
| INBOX | worker reports are unread |
| WORK | a worker is running, busy or waits for permission, or a watch exists |
| IDLE | none of the above |

## Process cell

Example: `T12/30 · ctx 62% · cache 41m! · shift ~9 msg`. Shorter forms drop parts.

| Part | Meaning |
| --- | --- |
| T12/30 | turns on the live claude process over [chat] reset_turns; 0 with no live process |
| ctx 62% | the last turn's context tokens over [chat] reset_tokens; – when unknown |
| cache 41m | estimated minutes left of the prompt cache (60 min TTL from the last reply or keepalive ping); cold when none |
| ! | the last turn wrote at least half of its input to the cache (a cache rebuild) |
| shift \~9 msg | about 9 entries until the older view moves to the next 256-entry cut |
| ↻ tokens | first turn after a reset: the context reached [chat] reset_tokens, or claude's context was full |
| ↻ turns | first turn after a reset: the process reached [chat] reset_turns |
| ↻ restart | first turn after a reset: the process died, or a turn failed or was cancelled, so claude restarted |

## Terminal status

The chat reports its state to the terminal with OSC 7501 (Program Status Protocol), so Rex can show it. The first state that matches wins.

| State | When |
| --- | --- |
| working | `/hold` is active; the message reads `holding <filter>` |
| working | a chat turn is running |
| working | a cell (`!`, `!!` or a `!<runtime>` fence) is running |
| blocked | worker reports are unread at the prompt; Rex shows a question that reads `1 worker report` or `N worker reports` |
| done | the last turn replied and you submitted nothing since |
| idle | anything else, including a nap and background workers with no turn |

- A worker report that arrives during a turn or a cell does not change `working`. A very short cell may never show `working`.
- Reports go only to Rex: `[chat] terminal_status` is on, stdout is a terminal and `REX_BLOCK` is set. `NO_COLOR` does not affect them.
- In a split `--connect` chat only the prompt pane reports, for the turn and for the reports of its thread. The output pane never reports, so an output pane alone shows no state.
- A tmux server that you start from Rex keeps `REX_BLOCK`. A client that you attach to it later from another terminal still gets the reports, and loses the ralph alert at the prompt.
- Inside tmux, set `allow-passthrough on`.
- On exit the chat clears the state. A hard kill (SIGKILL) cannot clear it.

## Terminal title

At start the chat sets the terminal title to `ralph · <name>`. In a thread chat the name reads `<session name> · <thread>`. On exit the chat restores the old title.

- The title is off when stdout is not a terminal or `[chat] terminal_title = false`. `NO_COLOR` does not affect it.
- Inside tmux the title reaches the outer terminal only with `set-titles on`.
- A hard kill (SIGKILL) does not restore the old title, and neither does a crash of the status watcher.
