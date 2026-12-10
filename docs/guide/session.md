# Chat session

What chat prints at start, the reply it suggests, what it records for the model, and when it restarts claude.

```text
ralph chat --skip-summary
/hold w1
/watch stop w1
```

## Startup recap

Before the first prompt, after the leftover-workers hint, chat prints a short recap of where
the log ended. It calls no model and costs $0. The log has no session marker, so "last
session" is the end of the log.

```text
last session · 2h ago
  you: <first non-empty line of the last user message>
  next: <Next step line of the last assistant reply>
  live: 2 workers · 3 unpushed
```

- `next` is the last line of the last assistant reply that starts with `Next step:` or
  `Next:` (any case; leading `*`, `_`, `-`, `>`, `#` are ignored). The suggested reply
  itself is not used: it lives only in memory and is not saved.
- `live` comes only from live reads at start, never from summaries: the running workers of
  this store, and the commits in the current directory that are not pushed to the upstream
  branch. The git read stops after 2 seconds; a timeout, no upstream or no repo counts as 0.
  A zero count is left out, and so is the whole line when both are 0.
- Each line is cut with `…` to the wrap width (`--wrap-width`, `RALPH_WRAP_WIDTH` or
  `[chat] wrap_width`, capped by the terminal width). Corrupt log lines are skipped. The
  text has no color.
- Nothing prints when the log is empty or has no assistant reply. `--skip-summary` skips
  the recap for one run and `[chat] resume_summary = false` turns it off; see
  [CLI reference](../cli-reference.md) and
  [Configuration: `[chat]`](../configuration.md#chat---persistent-chat).

## Suggested reply

The model ends each reply with a final line `Next step: <the exact words the person can say>`.
After the turn, ralph reads the last line that starts with `Next step:` or `Next:` (the
same reader as the startup recap), strips one outer pair of `"` or backticks, and trims it.
That text fills your next prompt, with the cursor at the end.

- No line, an empty text, or a control character or line break gives no suggestion. There
  is no error and no notice, and the text is never cut.
- The suggestion shows only in the first prompt after the turn that set it.
- It fills the prompt only after a normal reply, and not when a schedule approval question
  was shown after that turn.
- Held or queued text always wins: a kept message, a held draft or queue entries replace
  the suggestion, and queued text that ralph sends by itself drops it.
- Enter sends it, and you can edit or clear it; see
  [Keys at the prompt](../keys.md#keys-at-the-prompt). Clearing it and pressing Enter
  follows the normal empty-submit rule.
- Its color is `[theme.input] suggestion`; see
  [Configuration: input colors](../configuration.md#input-colors-themeinput). With
  `NO_COLOR` or no TTY it is not colored. A suggestion sent unchanged keeps that color in
  scrollback, which marks it as accepted.
- There is no tool call, so a reply costs one model call. The chat has no suggestion tool,
  so a custom `prompt_file` that tells the model to call one gets none; the model has to
  write the Next step line.

### Auto hold

A suggestion that is exactly `/hold`, `/hold <target>` or `/hold <t1> <t2> ...` enters that
hold at once, with no pre-fill, when `[chat] auto_hold` is on (the default), the turn
replied normally and no draft or queue text is held. The hold is the same as a typed one;
see [Waiting: hold until a report](waiting.md#hold-until-a-report).

- The text must be exact: one ASCII space between tokens, no tabs, no double spaces, no
  leading or trailing whitespace, no duplicate target, case as listed.
- Every target must be a worker in the status list (any state: running, busy, permission,
  idle or done; a closed worker is no longer listed), an active watch as `watch:<name>`, or
  a schedule as `schedule:<id>`. A bare `/hold` needs at least one hold target and holds
  for anyone.
- Any other text, any unknown target, a Next step that skips a pending decision (see
  [Inspecting: stage](inspecting.md#stage)), or `auto_hold = false` pre-fills the text
  instead.
- ralph prints the dim line `auto-hold: <label> · Ctrl-Q to type`. `<label>` is `anyone`,
  the target, or the targets joined by `, `. Ctrl-Q returns to an empty prompt, and a
  pending report that does not match stays unread.

### Suggestion log

The first line you submit after a suggestion is pre-filled appends one record to
`suggestions.jsonl` in the store: `{ts, run, turn, outcome, suggestion, sent}`.

- `run` is the chat run id and `turn` is the turn that produced the suggestion, both as in
  `usage.jsonl`.
- `sent` is the trimmed submitted line: a model prompt, a local command or an empty submit
  alike.
- `outcome` is `accepted` when `sent` equals the suggestion, `extended` when `sent` starts
  with the suggestion and is longer, and `discarded` otherwise, including an empty `sent`.
- An auto hold writes its own record at once, with outcome `held` and `sent` equal to the
  suggestion.
- Exit without a submit (Ctrl-C, Ctrl-D) logs nothing, and neither does a suggestion that
  was never shown. A write failure only warns.

## Local command records

A local command that changes state the model reasons about adds one entry to the current
chat's log: the typed line, a newline, then `Result: <output>`, the text ralph printed.
Refusals and no-op results are recorded too, so `/send-it off` with no plan records
`Result: No send-it run. ...`. No model turn starts. The model sees the entry before its
next message.

- Recorded: `/send-it off`, `go`, `edit`, `save` and template use (`/send-it <ticket>
  <name>`) or a refused proposal; `/watch start|stop`; `/schedule cancel`; `/inbox drop`;
  `/nudge <id> <text>`; `/stage add|done|edit`. For `/thread` commands, see
  [Threads: what the model sees](threads.md#what-the-model-sees).
- Not recorded: read-only commands (`/send-it status|templates`, bare `/send-it`,
  `/workers`, `/costs`, `/inbox list|peek`, `/watch list`, `/schedule list`, `/stage`,
  `/stage raw` and `/stage` usage, `/diff`, `/view`, `/help`, `/config`, history commands)
  and usage text. The model reads that state with its own tools.
- `@<id> <text>` keeps its own entry; see
  [Workers: talk to a worker with @id](workers.md#talk-to-a-worker-with-id).
- A `/send-it` stop or done notice, including a takeover and a queued `/send-it off`, adds
  `[ralph] <notice>`.
- These entries are never tagged as decisions.

## Process reset

One `claude` process serves many turns. After a turn, ralph drops it, and the next turn
starts a fresh one from the stored chat memory, when one of these holds:

- The turns on this process reach `[chat] reset_turns`.
- The context tokens of the last assistant message reach `[chat] reset_tokens`.
  No usage means no token trigger.
- claude reports that its context is full. That turn counts as failed: a warning, no reply
  stored, and the turn's usage row is still written.

The keys and their defaults are in
[Configuration: `[chat]`](../configuration.md#chat---persistent-chat). The status bar shows
the turn and context counts and marks the first turn after a reset; see
[Status bar: process cell](../status-bar.md#process-cell).

Compaction stays off. A restart waits up to 10 seconds for a running nap, with a spinner,
and then loads the memory. A nap that has not started yet when the restart loads is not
waited for: its nodes show as pending.

## See also

- [CLI reference](../cli-reference.md)
- [Status bar: process cell](../status-bar.md#process-cell)
- [Keys at the prompt](../keys.md#keys-at-the-prompt)
- [Waiting](waiting.md)
- [Threads: what the model sees](threads.md#what-the-model-sees)
- [Configuration: `[chat]`](../configuration.md#chat---persistent-chat)
