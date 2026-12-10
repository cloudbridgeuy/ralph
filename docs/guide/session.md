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

## See also

- [CLI reference](../cli-reference.md)
- [Configuration: `[chat]`](../configuration.md#chat---persistent-chat)
