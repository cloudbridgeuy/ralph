# Workers

Talk to background workers, read their reports, and answer what they ask.

```text
/workers
@w1 rebase first
/nudge w1
/inbox list
/inbox 2
/answer w1 r1 allow_once
```

```bash
ralph inbox post --store .ralph --from ci report.txt
```

## Reports reach the inbox

A worker sends its result as a report. Reports land in the chat inbox and never interrupt
what you type: the prompt is redrawn in place within half a second, and your draft and
cursor stay. The status bar counts the unread reports.

The inbox is a queue, oldest first. Each report has a position from 1. When a report
leaves the queue (you send it to the model or drop it), the later positions move up. A
report leaves the queue only then; nothing expires.

A report has a status: `done`, `blocked` or `question` from a worker; `check` and
`warning` from ralph; `watch` from a watch; `report` from an outside program; and
`merged`, `view` or `thread-closed` from a thread. `blocked` and `question` need you.

A worker that waits on a permission request shows `permission`, whatever its reports say.
A worker whose process exited shows `gone` until you close it; ralph does not nudge or
[auto-continue](waiting.md#auto-continue-after-an-api-error) it. After you, the model or a nudge send a worker a message, its last
`done`, `blocked` or `question` no longer counts, and it shows as working until its next
report.

## Inbox commands

A report that leaves the queue is recorded in `inbox-history.jsonl` in the store.
Reports that left before this file existed are not listed.

Each `/inbox` form is on [Slash commands: /inbox](../slash-commands.md#inbox). Positions
are whole numbers from 1. A position that is not in the queue prints
`No report N. /inbox list shows the queue.` and changes nothing.

| Command | Starts a turn | What else you see |
| --- | --- | --- |
| `/inbox`, or Enter on an empty prompt with reports unread | yes | With nothing unread, `/inbox` prints `No unread reports.` and Enter does nothing |
| `/inbox next`, `/inbox N` | yes, when the report exists | The same, for one report |
| `/inbox list` | no | One row per report: `#<position>  <worker>  <status>  <age>`; age is `12s`, `5m`, `3h` or `2d`; `No reports.` when empty |
| `/inbox list --all` | no | Every unread report and the last 50 that left the queue, newest first: `id N  #<position> or -  <worker>  <status>  <unread, sent, send-it, dropped or dismissed>  <age>  <dismiss reason>`; `No reports.` when empty |
| `/inbox peek N` | no | The report in full; it stays in the queue |
| `/inbox peek --all <id>` | no | The report with that id in full; `No report id <id> in the last 50. /inbox list --all shows them.` when it is not there |
| `/inbox drop N` | no | `Dropped report N.`; the report is kept in `inbox-drops.jsonl` in the store |

`[chat] empty_submit` changes what Enter on an empty prompt does (see
[Configuration](../configuration.md#chat---persistent-chat)). Any other `/inbox` word
prints `Usage: /inbox [next | N | list [--all] | peek N | peek --all <id> | drop N]`; `/inboxfoo` is a normal
message.

Each printed report sits under a header box, `● worker <id> · <status>`, colored by
status, with its text as markdown. Without a terminal, or with `NO_COLOR`, the header is
plain text: `[worker <id> · <status>]`. The model always gets the plain form.

## Inbox alerts

A report that lands while chat runs plays a sound (Glass on macOS, else the terminal
bell). With `inbox_alert_notification` on, it also sends a system notification
(`osascript` on macOS, else OSC 9, passed through tmux).
Reports already pending when chat starts never alert, and only inbox reports alert.

ralph does not know whether you look at the chat, so a report alerts while you watch it
too, unless `inbox_alert_unknown_focus = "silent"`. With both `inbox_alert_sound` and
`inbox_alert_notification` off, nothing alerts. When chat sends terminal status to Rex and
the report is a `blocked` question, Rex shows the alert and ralph stays silent; during a
turn, a cell or `/hold`, ralph still alerts. The keys and the flags that turn an alert off
are on [Configuration](../configuration.md#chat---persistent-chat).

In a split chat (`ralph chat --connect` with `--prompt` and `--output`) only the prompt
pane plays the sound, sends the notification and reports the state to Rex. An output pane
with no prompt pane is silent: it prints the notice and nothing else.

Over `--connect`, split or not, a `blocked`, `question` or `check` report alerts, and so
does a `/send-it` that stops. A `done` report prints its line without an alert.

`/mute` or `ralph mute` silences alerts for a while without a restart. The mute lives in
the root store's `mute.json`, so the main chat, its threads, `--connect` chats and
`ralph mute` share it, and a running chat sees a change on its next poll. A mute only
silences more: an alert that a config key or `--no-inbox-sound` / `--no-inbox-notification`
turned off stays off, and `/unmute` or `ralph mute off` does not turn it on.

## Worker check

Every `worker_check_secs` seconds (default 60) chat looks at each running worker. A
worker that stopped without a report gets one nudge: "You stopped without calling report.
Call the report tool now: done, blocked or question." Only a report that lands after the
nudge lets it be nudged again.

Each change that needs you, such as a worker still silent after the nudge or a pending
permission request, posts one inbox message with status `check`. It raises the usual alert
and never counts as a report. A worker that has exited gets only its exit message. A
Cursor permission wait posts no `check` message, because the Cursor worker posts its own
alert for each request. An opencode permission wait posts one that tells the model to ask
you and pass your answer on with `reply`. A restart of the chat keeps the last report of
each worker, so the check does not start over.

## Worker status

A worker can set a one-line status (at most 120 characters) without sending a report. It
costs no turn and lands in no inbox. `/workers` shows the newest status with its age, and
`/workers <id>` shows the last five. Workers set it when they start and when their work
changes. Closing the worker removes it.

After a test assertion fails, before editing, the worker calls `set_status` with the
required `text` and `red="assertion_failed"` and waits for the reply. It does not signal
build errors. For a transient capture error, it retries before editing. When snapshots are
off, capture is unavailable. The signal is a worker statement. It cannot prove which
tests ran or when the failure happened.

## Keepalive

Claude keeps its prompt cache for one hour. While chat waits at the prompt or in `/hold`,
ralph sends the claude process a short ping, `PING. Reply with only PONG.`, about 50
minutes after the last reply or ping. That keeps the cache warm, so the next real turn
does not pay to rebuild it. A ping costs a cache read; it is written to the usage ledger
as a `ping` row, and it is not added to the chat memory.

- Pings stop `[chat] keepalive_hours` (default 4) after the last real turn; `0` turns
  keepalive off.
- A ping never runs once the cache is cold (an hour since the last activity), so a laptop
  that wakes after an hour sends none. The clock is wall time, so sleep counts as idle.
- After three failed pings in a row, pings stop until the next real turn.
- A ping that hangs is killed after 60 s, and the next turn starts a new process.
- A turn you start during a ping shows `Waiting for response...` until the ping ends. A
  Ctrl-C in that wait cancels the turn before anything is sent.

## External reports

Any program can post a report to a chat inbox with
[`ralph inbox post`](../cli-reference.md#ralph-inbox), so a script or a CI job can reach
you. The report arrives from `external:<source>` with status `report`.

A chat that is open picks the report up within half a second, like any report: it counts
as unread, shows under `/inbox`, and raises the usual alert. It never starts a turn by
itself. `/hold external:<source>` waits for it. A closed chat finds it at its next start.
The model reads the text as untrusted data. The text rules and the
refused characters are on the [CLI reference](../cli-reference.md#ralph-inbox).

## Answer a permission request

`/answer <worker> <request> <option>` answers a worker's permission request without a
model turn. Its blocked notice lists the request id and the options. ralph prints the
worker's answer or the error.

The main chat can ask too. In the terminal you answer with
`/answer @chat <token> allow_once|deny|allow_always`; the token on screen works once. A
used or old token prints `No matching main chat permission request.`, and a bad option
prints `Invalid option; use allow_once|deny|allow_always.` Leaving the chat denies every
pending request.

## Nudge a worker

`/nudge <id> [text]` asks a worker for one line of progress. ralph sends it itself, so it
starts no model turn and costs nothing. During a turn it waits in the queue.

- The default text is: "Nudge: reply with one line of progress (current step, blocker),
  then keep going on the same plan." Text after the id replaces it.
- A bare `/nudge` picks the only running worker. With none it prints
  `/nudge: no workers running`; with two or more it prints
  `Usage: /nudge <id> [text]; running: <ids>`. A first word is always the id:
  `/nudge hi there` sends `there` to worker `hi`.
- ralph prints what the worker did with it, for example `Sent to worker GUZ-1; busy.` or
  `Sent to worker GUZ-1; no reaction after 5s.`
- A worker that waits on a permission request gets nothing:
  `/nudge: worker <id> waits on a permission request; answer it by request id.`
- An unknown or closed id, or a failed send, prints `/nudge: <error>`.
- A nudge counts as a go-ahead, so a worker that stalls again later gets a new
  [auto-continue](waiting.md#auto-continue-after-an-api-error).

## Talk to a worker with @id

A line that starts with `@<id>` and a space sends the rest of the line to that worker as
written. It starts no model turn and costs $0. During a turn it waits in the queue; during
a `/send-it` run it takes the run over, like any typed line.

- Only a leading `@` counts. A multi-line paste is sent whole. An `@` inside a line, an
  email address, a bare `@` and `@ text` are normal messages.
- `@@` sends a normal message with one `@` removed:
  `@@GUZ-1 hi` sends `@GUZ-1 hi` to the model.
- ralph prints the same line as `/nudge`, for example `Sent to worker GUZ-1; busy.`
- Refusals print `@<id>: <reason>`: empty text, a merged thread's id (`thread:<name>`), an
  id that is not a worker of this chat (the line lists the running ids), or a worker that
  waits on a permission request. A worker of a scheduled task is refused too.
- The sent line goes into chat memory as your message with its result, so the model sees
  it on its next turn.
- The `@<id>` is highlighted like a `/command`, and Tab after `@` completes worker ids.

## See also

- [Slash commands: talk to workers](../slash-commands.md#talk-to-workers)
- [Headless workers](headless-workers.md)
- [Keys: Tab completion](../keys.md#tab-completion)
- [Status bar](../status-bar.md)
- [Configuration: `[chat]`](../configuration.md#chat---persistent-chat)
- [CLI reference: ralph inbox](../cli-reference.md#ralph-inbox)
