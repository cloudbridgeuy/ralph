# Waiting

Queue messages during a turn, hold for a report, watch a command, and run tasks later.

```text
Ctrl-Q
/hold w1
/watch start make test -- fix what fails
/watch list
/schedule list
/schedule cancel nightly
```

## Queued messages

Ctrl-Q during a turn, or typing text, opens the queue editor. The turn keeps running; its
output is held until the editor closes. Typed text seeds the editor, so no typing is lost.
The editor keys are on [Keys: queue editor](../keys.md#keys-in-the-queue-editor).

- Enter adds the draft as a queue entry. A read-only command, such as `/workers`,
  `/inbox list` or `/watch list`, runs at once instead and is not queued. Commands that
  change something, such as `/hold`, `/nudge` or `/watch start`, stay queued.
- A queued draft leaves the screen; a dim `queued N` line takes its place. The text shows
  again above its own reply when it is sent.
- After a normal reply, ralph joins the entries with a blank line and sends them as one
  message. A `!` cell or a `/thread` entry runs alone, in typed order.
- Ctrl-Q in the editor backs out and holds the queue. After a held queue, a cancel or a
  failed turn, ralph sends nothing and puts the entries in the next prompt.
- Nothing sends while the editor is open.
- When ralph exits during a turn, the entries and typed text go to the chat history, and
  stderr gets one line: `N queued message(s) not sent; saved to history.`

The status bar shows `QUEUED N` or `HELD N`; see
[Status bar: mode block](../status-bar.md#mode-block-first-match-wins).

## Hold until a report

`/hold [<target> ...]` waits, with no prompt, for one report. ralph runs that report as a
normal inbox turn and starts no model turn of its own. During a turn the command is queued.

- A target is the exact sender: a worker id, `watch:<name>` or `schedule:<id>`. A bare
  `/hold` takes a report from anyone. `/hold ci` does not match `watch:ci`.
- With two or more words, the line is a hold only when every word is a known target, so
  `/hold on, check the CI first` stays a message.
- The hold is one shot. The first matching unread report starts a turn and the hold ends.
  A matching report that is already unread starts at once. If the report left the queue
  before ralph read it, you see `That report left the queue. /inbox list shows the queue.`
- When every target is a worker that exited and no matching report waits, the hold ends
  with `<targets> exited; no report is pending`. A bare hold, watches and schedules stay
  open.
- In the split pane, the status line shows the hold duration and the footer names targets in order when they fit, otherwise showing a count.
  Ctrl-C first clears a draft or exits history search; with an empty prompt it ends the hold.
- Ctrl-Q, Ctrl-D or Ctrl-C leave the hold; see [Keys: /hold](../keys.md#keys-during-hold).
- With `[chat] hold_progress` on, one dim line per held worker shows its state, rebase
  step and commits, for example `GUZ-1162 · held 14m · busy · rebase 9/15 · 3 commits`.

The model can suggest `/hold`; with `[chat] auto_hold` it runs without a keypress. See
[Chat session: auto hold](session.md#auto-hold).

## Watches

A watch runs a shell command next to the chat. When it ends, one `watch` report reaches the
inbox with the exit code, the output tail and your follow-up. It never interrupts the chat.

- `/watch start [--persistent] <command> -- <follow-up>` prints
  `Started <kind> watch <id>.` The id is the lowest free `watch:w<n>`.
- `/watch list` shows the id, kind, time left and command.
- `/watch stop <id>` kills the watch and posts one stopped report. `w1` and `watch:w1` both
  work.
- A persistent watch runs again with its time left when the chat restarts. Closing the
  chat kills every watch and posts nothing.
- Every watch has a timeout, `[chat] watch_timeout_secs` (1 hour) unless it sets its own.
  At the limit, the report says `timed out after <n>s and was killed`.
- The status bar shows running watches after the workers.

The model starts a watch with its `watch` tool. It must show you the exact command and wait
for your approval first.

### What the model may do with watches

The model lists watches with `watch_list` on any turn. It stops them with `watch_stop`
only on your own turn, and only when your latest message asks.

## Scheduled tasks

The model proposes a task with its `schedule` tool: a shell command, or a worker with a
brief. Nothing runs until you approve it.

- The approval is a y/n question at the prompt. A worker task shows its brief and
  `Base: origin default branch at fire time. Never pushes.`
- `y` arms the task. `n` or Ctrl-C cancels it.
- A notice that arrives during the question prints above it, and the question's last line prints again below.
- Tasks run only while `ralph chat` runs. A command runs as the watch `schedule:<id>`. A
  worker runs as `sched-<id>` on branch `worker/sched-<id>`, cut from origin's default
  branch (or `[chat] worker_base`), on the harness in
  [`[schedule]`](../configuration.md#schedule---scheduled-workers). It never pushes.
- A task missed while the chat was off fires once, late, at the next start.
- A repeating task (`every 6h`, `daily 02:00`) asks once:
  `this one approval covers every run.` At most 5 repeating tasks exist.
- A repeating worker stops when its last run needs you, or when it finds that
  `the previous run's branch worker/sched-<id> is still open`. Land or close the branch,
  then ask for the schedule again.
- `/schedule` lists the tasks. `/schedule cancel <id>` removes one and stops all further
  runs; a running worker keeps its worktree and branch.

## When a worker hits an API error

An API error that stops a worker's turn can leave a `blocked` report in the inbox.
Read the report for the error. To resume a worker that is still live,
[send it a message with `@id`](workers.md#talk-to-a-worker-with-id).

## See also

- [Slash commands: /hold](../slash-commands.md#hold)
- [Slash commands: /watch](../slash-commands.md#watch)
- [Slash commands: /schedule](../slash-commands.md#schedule)
- [Workers](workers.md)
- [Status bar](../status-bar.md)
- [Configuration: `[chat]`](../configuration.md#chat---persistent-chat)
