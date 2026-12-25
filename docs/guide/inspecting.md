# Inspecting

See what changed, which workers run, what they cost, what the model read, and what is open.

```text
/diff
/diff last 3
/diff worker w1 last 2 --stat
/diff now
/workers
/workers w1
/workers costs ticket 7d
/search GUZ-709
/stage
```

```bash
ralph usage by ticket
ralph chat history stats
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

- The last 20 turns of the chat, and of each worker, stay. A worker's spawn snapshot stays
  until the worker closes, and counts as one of its 20.
- Tracked files are kept even when ignored. Untracked files follow `.gitignore`, so keep big
  files out with `.gitignore`.
- A store inside the repo is left out of the snapshots.
- Workers snapshot their worktree at spawn and after each turn. Each worker report ends with
  one change summary line. [`[workers] report_changes`](../configuration.md) switches to
  diffstats since spawn and since the last turn, or turns the block off.
- A `done` report can also show an advisory test review before the change block. It compares
  snapshots from worker-declared assertion failures, and caps the section at 60 lines.
  `no red run known` marks test changes without a known prior failure. `test comparison
  unavailable` means the comparison failed or snapshots were unavailable. Neither blocks
  the report or a merge. Signed test edits appear in diff blocks. An unreadable test
  file is named as unavailable while other files can still be compared. Without a red,
  an unreadable changed test file counts as a test change. Edits made and undone between
  signals can be missed.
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

## Costs

`/workers costs` prints all-time token totals from the global usage ledger, so closed
workers count. `/workers costs [harness|model|role|ticket] [today|7d|all]` picks a view and
a window; the forms are on [Slash commands: /workers](../slash-commands.md#workers).

- `main` is the chat with its keepalive pings, `nap` the memory summaries, `ask` the
  calls of the removed `ralph ask` in older rows, and workers show under their harness.
- USD is list price times tokens. USD from token prices starts with `~`, because it is an estimate:
  it ignores provider discounts and surcharges. HARNESS USD is what the harness reported,
  as a cross-check.
- `no price` means the model has no list price. A trailing `+` means part of the cost is
  unknown, so the number is a lower bound.
- Old codex rows show `excluded`: their tokens count, their dollars do not.
- The `ticket` view joins worker rows to the worker's ticket; spend with no worker, such as
  chat turns and naps, shows as `unknown`.

## Usage rows

Every model call that reports usage appends one row to the global usage ledger,
`<config dir>/usage.jsonl`, or the file in `[usage] ledger`: chat turns, keepalive pings,
naps and workers. All stores share it. See
[Configuration: `[usage]`](../configuration.md#usage---usage-ledger-location).

## Read `ralph usage`

`ralph usage` reports on the ledger. It never writes the ledger and calls no model. The
forms, filters and flags are on [CLI reference: ralph usage](../cli-reference.md#ralph-usage).

- Dollars are list price and read `$X est.`. A harness's own figure never replaces them.
- A total with unpriced rows is a lower bound and reads `+ no price`. A daily chart bar
  reads `$X*` with the legend `* = some rows have no price`. The legend
  `? = day with rows but no price` shows only when the trend line has a `?`.
- Other states: `excluded` (old codex rows), `no data` (a cursor spawn with no usage row).
  A ticket of `unknown` is spend with no worker: chat turns, naps and asks.
- `in` counts only uncached input; cache reads and writes are in `ralph usage cache`.
- Tickets come from the workers log of each store. Two stores that reuse a worker id at the
  same time can join to the wrong ticket.
- Bad lines are skipped and counted: `malformed lines skipped: N`.
- `ralph usage cache` adds sections on cost per claude process, keepalive periods, cache
  misses and a saving estimate. The estimate is not a measurement.

## Search history

`/read`, `/zoom`, `/recall` and `/search` print the chat memory with the same text the
model's history tools see. They start no turn and run during a turn too.
`ralph chat history <tool> <words>...` does the same outside the chat.

- `/read <id> [raw|summary]`, `/zoom <id>`, `/recall <regex>`, `/search <words>`. Pass the
  `next cursor:` value with `--cursor <c>` for the next page.
- `/rules` lists the entries tagged `rule`, or says `no entries tagged rule`.
- Bad words print the tool error, for example `Missing or empty string argument 'id'.` for
  a bare `/zoom`; they are never sent to the model.

## History stats

`ralph chat history stats` reports how the model used the history tools: calls per tool
and source, empty and failed shares, chains of weak searches, hits never opened, turns with
no history call, and zoom depth. It makes no model call and costs nothing. For a thread,
pass `--thread` or `--store` before `history` or after `stats`.

## Stage

The stage is a short list of open items that the model keeps and gets with your turns:
decisions, things it owes you, and follow-ups. It also shows workers that need you, other
workers, watches, schedules and unread inbox items.

- `/stage` shows the stage in sections: `Needs you`, `Open` and `Running`. It starts no
  turn. `/stage raw` shows the exact text the model gets.
- `/stage add <decision|owed|followup> <text>`, `/stage done <id>` and
  `/stage edit <id> <text>` change it as you.
- Owed and follow-up items expire after about 30 turns; decisions never expire.
- The status bar shows `stage N` when there are items.

After each reply, ralph checks the reply's `Next step:` line against the open decisions and
the workers that need you. When it names none of them, a notice prints:
`Next step skips pending decision: <labels>`.

## See also

- [Slash commands: /diff](../slash-commands.md#diff)
- [Slash commands: /workers](../slash-commands.md#workers)
- [Slash commands: /stage](../slash-commands.md#stage)
- [CLI reference: ralph usage](../cli-reference.md#ralph-usage)
- [Workers](workers.md)
- [Configuration: `[changes]`](../configuration.md#changes---diff-pager-and-turn-snapshots)
