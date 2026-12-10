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
