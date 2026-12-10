# Inspecting

See what changed, which workers run, and what their tickets and PRs say.

```text
/diff
/diff last 3
/diff worker w1 last 2 --stat
/diff now
/workers
/workers w1
```

## See what changed

`/diff` shows what the chat or a worker changed. It starts no turn and calls no model. The
forms are on [Slash commands: /diff](../slash-commands.md#diff).

- Ranges count back from the newest finished turn; there are no absolute turn numbers.
- Words after the range go to `git diff`: `/diff -U1 -- src` or
  `/diff worker w1 last 2 --stat`. Quotes and backslash escapes work; an open quote prints
  `/diff: unclosed quote`.
- An empty range prints `no changes` and runs no pager.
- With snapshots off, or with too few turns, `/diff` prints one line and runs nothing.
- After a rebase the counts can include upstream commits; then a note says so.

The pager comes from `[changes] pager`. An unknown value warns
`[changes] pager = "..." is unknown; using git` and uses `git`. See
[Configuration: `[changes]`](../configuration.md#changes---diff-pager-and-turn-snapshots).

## Turn snapshots

Unless `[changes] enabled = false`, ralph snapshots the repo before and after every turn,
into a side git dir in the store. Your repo, its refs and its objects are untouched. A chat
outside a git repo takes no snapshots. A snapshot failure warns and never stops the turn.

- The last 20 turns of the chat, and of each worker, stay.
- Tracked files are kept even when ignored. Untracked files follow `.gitignore`, so keep big
  files out with `.gitignore`.
- A store inside the repo is left out of the snapshots.
- Workers snapshot their worktree at spawn and after each turn. Each worker report ends with
  two diffstats: since spawn and since the last turn.
- To take back the space, delete `<store>/snapshots/<repo>.git`. That drops the history of
  the chat and of every worker on that store.

## The model reads changes

The model reads the same diffs with its `changes` tool: the last N turns, one turn N back,
or a worker since spawn. Long output is cut with a note that says how to narrow it. When a
rebase pulled in upstream commits and ralph cannot take them out, the output ends with
`note: could not separate upstream commits from these snapshots; counts may include commits pulled in by a rebase`.

## List workers

`/workers` lists the live workers; `/workers <id>` shows one in detail. Neither starts a
turn. An id that is not live prints `No live worker <id>. /workers lists them.`

| Column | Shows |
| --- | --- |
| ID, HARNESS | the worker and its harness |
| STATE | the status bar state |
| REPORT | the worker's newest status, or its last report, with its age |
| HEAD | the last commit of the worktree |
| +/- | lines added and removed and files changed against the base, `?N` untracked |
| BEHIND | commits on `origin/<base>` that the worker lacks |
| TICKET, PR | the ticket state and the PR, see below |

BEHIND reads the local `origin/<base>` ref, so it is stale until a fetch. A missing value
shows `-`, a failed lookup `?`, a lookup not done yet `…`. When the table does not fit, or
with `[workers] view = "list"`, each worker shows as a block:

```text
● GUZ-844 · claude · busy
  report  done 12m ago
  head    2f7f8c0 fix(chat): exact /help, width-wrapped…
  diff    +120 -40 in 3 files ?2 · 2 behind origin/main
  ticket  In Progress
  pr      #12 open
```

`/workers <id>` adds the branch, worktree, base, markers, heartbeat, every kept status and
the last 5 reports.

## Ticket and PR lookups

- TICKET is the state of the worker's ticket, read with `mcptools` from Linear or Jira. A
  worker with no ticket tracker shows `-`.
- PR is the newest PR of branch `worker/<id>`, from `gh pr list`: `#12 draft`, `#12 open`,
  `#12 approved`, `#12 changes`, `#12 merged` or `#12 closed`. No PR shows `-`.
- `/workers` never waits. A missing or stale result shows `…` and starts one background lookup;
  the next `/workers` shows the result. A timeout, an error or bad output shows `?`.

The keys are on [Configuration: `[workers]`](../configuration.md#workers---workers-remote-lookups).

## See also

- [Slash commands: /diff](../slash-commands.md#diff)
- [Slash commands: /workers](../slash-commands.md#workers)
- [Workers](workers.md)
- [Configuration: `[changes]`](../configuration.md#changes---diff-pager-and-turn-snapshots)
