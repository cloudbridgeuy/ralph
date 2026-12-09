# send-it Guide

`/send-it` runs an approved plan with no input from you. You give instructions. The model writes them as a plan of numbered steps, and each step has an exit criterion. You read the plan and approve it one time. Then the chat runs the steps until the plan is done or the run stops. This guide shows the tasks. For the full behaviour and the exact notices, see [ralph chat: /send-it](../contributing/ralph-chat.md#send-it).

It describes the behaviour of the current release.

## Propose a plan

Type `/send-it <instructions>` in the chat. This sends one turn to the model. The model writes the plan and does not start the work. ralph stores the plan as `<store>/send-it/run.toml` and shows it. The last line of the view shows the hash and the state. The plan is not approved yet.

- If the turn stores no plan, ralph tells you. Ask again with clearer instructions.
- A step with no exit criterion is refused. The model must give each step a check that ralph can measure.
- A new proposal replaces a plan that is not approved.
- While an approved plan is active, ralph refuses a new plan. Stop it with `/send-it off` first.
- A bare `/send-it` shows the usage and the default caps.
- `/send-itx` is a normal message.

## The plan file

The plan is a TOML file. You can edit it with `/send-it edit`. A plan has a goal, one or more steps, the allowed actions, grants and caps:

```toml
goal = "ship GUZ-1"
allowed = [{ kind = "spawn", harness = "codex" }, { kind = "reply" }, { kind = "close" }]
grants = []

[[steps]]
do = "spawn a codex worker for GUZ-1"
criterion = { kind = "worker_done", worker = "GUZ-1" }

[[steps]]
do = "run the checks"
criterion = { kind = "check_passes", command = "cargo xtask lint" }

[caps]
turns = 15
usd = 5.0
judge_rounds = 2
```

After you approve, the file also has an `[approved]` table. It holds a signed record of your `/send-it go`: `kind`, `subject_hash` (the full hash of the plan), `at`, `peer_uid`, `nonce` and `mac`. ralph signs it with a key that lives only in the chat process memory. Do not write it yourself. A record that is missing, edited, copied from another run or written by hand is not an approval, and an old `approved = "<hash>"` line counts as an unsigned record. ralph checks the record each time it reads the plan: before a turn, at each run step and in the status line. A bad record stops a run, as a plan change does, and the stop text gives the reason: `the run plan changed or lost its approval: the signature does not match this chat (edited, or from before a restart)`. The end block `Why:` line adds the same reason.

## Review and approve

- `/send-it status` shows the stored plan. The last line shows its hash and its approval: `<hash> · not approved · /send-it go to approve`, `<hash> · approved`, or `<hash> · stopped at step N/M · /send-it go to resume from step N`. When `run.toml` has an `[approved]` record that ralph refuses, one more line comes before it: `Approval in run.toml refused: <reason>. Type /send-it go to approve.` The reasons are: `not signed by this chat` (also for an old `approved = "<hash>"` line or a record that does not parse), `the signature does not match this chat (edited, or from before a restart)`, `the record is not a /send-it go approval` and `the plan changed after it was approved`. `/send-it go` prints the same line first. A record from before a restart gives no line until you type `/send-it go` once in this chat.
- Each step shows a header line with its kind and title, for example `1. worker · collect evidence`. The kind follows the exit criterion only: `worker` for a worker step, `check` for a check or watch step, `judge` for a judge step. The task text never changes the kind. The title is the first line of the task. Under the header, the full task shows as an indented block of short lines. The `exit:` line follows on its own line. In the terminal, ralph styles the headers, dims the plan hash and colours the state in the last line, and shows commands in code style. Only the terminal copy has styles. The model's brief is the plain `render_run` text, wrapped at 68 columns, with no status line. The logged note is the plain `render_status` text with the status line, at the terminal width.
- `/send-it edit` opens the plan in the chat editor (`[chat] editor`, `$VISUAL`, `$EDITOR`). After you save, ralph removes the approval and shows the plan again. If the file does not parse, ralph shows the error. Run `/send-it edit` again to fix it.
- `/send-it go` approves the plan and starts the run.
- `/send-it off` deletes the plan.

None of these starts a model turn, except the run that `/send-it go` starts.

`/send-it go` approves only the plan whose hash the last `/send-it` output showed, or a stopped plan whose hash is unchanged since the stop (see [Stops](#stops)). Type it at the prompt. ralph refuses a `/send-it go` that you queue while a turn runs.

The hash follows the content of the plan, not its layout. Any change to the content clears the approval, also an edit made outside ralph. A started run uses up the hash that ralph showed. To run the plan again, show it with `/send-it status`, then type `/send-it go`.

## Exit criteria

Each step has one criterion. The run goes to the next step only when the criterion is met.

- `worker_done { worker }`: the worker reports `done`. Any other report from that worker fails the step; see [Report moves](#report-moves). It takes an optional `verify` command that should exit 0 to confirm the claim; the plan view shows it on the exit line. A blank `verify`, or a `verify` that is not null on any other kind, is refused with `Step N: verify is only for worker_done`. Other unknown keys in a criterion are ignored. ralph runs it after the worker reports `done`; see [Verify a done report](#verify-a-done-report).
- `check_passes { command }` and `watch_passes { command }`: ralph alone runs the command as a watch, with no model turn. The model never sees the step line and does not run the command. The step is met when the command exits 0. Any other result stops the run as `CheckFailed`, and the notice names the exit code and the last lines of the output. If the watch cannot start, the run stops with a notice that says the check could not start and names the error. Put any work the check needs in an earlier step.
- `judge { question }`: the model answers the question with "met" or "not met" and one line of evidence. See [Judge steps](#judge-steps).

### Report moves

Each report moves the run one way:

| Report | From the awaited worker | From another source |
| --- | --- | --- |
| `done` | step met | ignored, the run waits |
| `question`, `blocked` | run stops | run stops |
| `check` and other kinds | run stops, step missed | ignored, the run waits |

A stop notice names the worker: `worker GUZ-1 needs you`. A question or a blocked report does not stop the run if the plan allows `reply` and the model replied to that worker in the turn that read the report. A report that arrives during a turn and is not read yet still stops it. If the plan does not allow `reply`, ralph refuses the model's reply, so the worker gets no answer, and the run stops.

A plan with a `worker_done` step and no `reply` action shows one `Warning:` line per such step, after the `Allowed:` and `Not allowed:` lines, before `Caps:`, in the plan view and in the `propose_run` result. The warning does not block approval. A plan where every step uses a `judge` criterion also shows one plan-level `Warning:` line, because each judge round costs one model turn; `check_passes` and `watch_passes` cost $0. A plan that mixes criterion kinds does not get this line.

## Judge steps

A judge step uses the chat model to decide if the step is met. The model must give a yes or no answer and one line of evidence of at most 300 characters.

If the answer is "not met", or the model gives no answer, that is a failed round. ralph sends the step again with the evidence. When the judge rounds are used up, the run stops. The default is 2 rounds. Set `judge_rounds` in `[caps]` to change it. The `Caps:` line of the plan shows the judge rounds only when the plan has a judge step.

## Caps and what counts

Each run has a turn cap and a cost cap. When the run reaches a cap, it stops.

- The plan sets the caps in `[caps]`. A plan with no caps uses `[chat] send_it_max_turns` (default 15) and `[chat] send_it_max_usd` (default 5.0). `[chat] send_it_verify` (`off`, `observe` or `enforce`, default `observe`) sets how `verify` commands count; a bad value is an error in `ralph config check`. The mode comes from the current config each time a run starts or resumes. ralph never stores it in `run.toml`, and it does not change the plan hash. See [configuration](../configuration.md).
- A grant (`turn_cap` or `cost_cap`) replaces that cap. The plan shows grants in a separate "You pre-approve" block, so you see them before you approve. A plan with no grants has no such block.
- These turns count toward the turn cap: step turns, judge turns, and report turns that settle nothing.
- The turn that reads a worker report and settles its step does not count.
- A check or watch step has no turn at all. ralph settles it from the watch outcome, so it adds no turn and no cost to the run.
- The cost of every run turn counts toward the cost cap, also the free report turns. A turn costs its own spend, not the running total of the claude process, so the run cost equals the sum of the status bar deltas of the run turns. Keepalive pings, naps and workers do not count.

Usage rows of run turns have the trigger `send_it`.

## Allowed actions

The plan lists the actions the run can do. Read this list before you approve. The plan view shows it as `Allowed:`, and shows every action kind not on the list as `Not allowed:`.

- ralph enforces some actions: spawn a worker (only with the listed harness), reply to workers, close workers (not with abandon), and start watches. A run can never create a schedule.
- Other actions (merge, push, open PRs, write to Linear, paid runs) depend only on the instructions. ralph does not block them.

If the model uses a tool that the plan does not allow, the tool is refused and the run stops. For the full list, see [ralph chat: /send-it](../contributing/ralph-chat.md#send-it).

## During a run

Before each step turn, ralph shows the step, the turns used and the cost against the caps. When a step is met, ralph tells you.

While a run continues, ralph shows no Next step pre-fill and does not hold on its own.

To take over, type a message, or leave the run's hold with Ctrl-Q or Ctrl-D. The run stops and your message runs as usual. A queued `/send-it off` stops the run and deletes the plan.

## Stops

A run stops when:

- it reaches a cap,
- a step misses its criterion, or its check fails,
- a worker asks a question or is blocked and the model did not reply to it under an allowed `reply`,
- the last judge round is not met,
- the plan changes or loses its approval,
- a turn ends with no reply,
- a schedule waits for your approval,
- the model uses a tool that the plan does not allow,
- the step waits for a worker that exited, its exit notice is posted and no report from it is unread,
- you take over.

Every run ends with one end block: a rule line titled `send-it DONE` (steps, turns, cost) or `send-it STOPPED`, a `Why:` line for a stop, what changed, the `Pending:` lines and a `Next:` line. A done run shows `decide item 1: <first pending>`, or `nothing to do` when none. A stopped run shows `/send-it go` when the plan is unchanged, and `/send-it status, then /send-it go` when it is not. A failed check shows the check command and its output. The block wraps to the terminal width (80 columns when ralph cannot read it). The `Pending:` lines come from the model's own `Pending:` lines in the run replies, plus a worker that was flagged. ralph asks the model for them in the run brief, and asks for no `Next step:` line. After a run ends, ralph drops any `Next step` pre-fill. After a stop the input box is pre-filled with `/send-it go` (`run_end_prefill`), or `/send-it status` when the plan changed, or nothing after `/send-it off` or after you take the run over; after a done run it is empty. Text you already typed in the input box is never replaced by the pre-fill, on a check stop or after a turn (`driven_fill`). The chat log and the inbox alert get a short notice, not the block. ralph shows no `step_result` tool line for a judge turn; an error from `step_result` still shows. ralph also posts an alert to the inbox. When all steps are met, ralph shows how many turns and how much cost the run used. This cost is the cost of the run turns only, with no pings, naps or workers. Worker cost shows in `ralph usage`, not in the run cost.

The model sees each stop and done notice, and the result of each `/send-it off`, `go`, `edit` and `save`, before its next message (see [Local command records](../contributing/ralph-chat.md#local-command-records)). `/send-it status` is not recorded.

After a stop or a finished run, the plan stays in `run.toml` without its approval, until you type `/send-it off`. You can save it as a template or propose a new plan.

To resume after a stop, fix the cause (for example, answer the worker), then type `/send-it go`. You do not need `/send-it status` first: the plan is the one you approved before the stop. If the plan changed since the stop, even an edit made outside ralph, show it with `/send-it status` first. The last line says `stopped at step N/M`, and the run starts again at step N, with fresh caps. Steps before N do not run again. ralph first checks if step N is already met. For a worker step, a `done` report from the worker moves the run to the next step; a worker that is running, or that last reported anything else, makes the run wait for its report and does not send the step again; a worker ralph does not know gets the step again. A check or watch step runs its command first: exit 0 moves on, any other result stops the run with `CheckFailed`. A judge step is judged first: not met sends the step again, and this first judgement does not count as a judge round. A met step prints `send-it: step N/M met`. If you edit the plan, its hash changes, and `/send-it go` starts at step 1. After a finished run, show the plan with `/send-it status`, then `/send-it go` starts at step 1.

For the exact notices, see [ralph chat: /send-it](../contributing/ralph-chat.md#send-it).

## Quit during a run

The run lives only in the chat process. If you quit the chat, the run ends. The next `/send-it go` starts at the step of the last stop of this plan, or at step 1 if it did not stop.

The signing key does not survive a quit. After you start the chat again, the plan is not approved, even if `run.toml` still has the record. Type `/send-it go` to approve it again. A record is also valid only until the plan is written again or `/send-it off` runs, so a copy of an old record does not approve the plan.

## Over --connect

`ralph chat --connect` runs every `/send-it` command on the served session: propose, edit, go, status, off, save and templates. Over `--connect`, any process that runs as your uid can connect and approve a plan with `go`. This is intended. Take-over is Ctrl-C only, `edit` opens the plan on the server host, and detaching does not stop a run. Frames, gates and limits: [ralph serve](../context/ralph-serve.md#send-it).

## Templates

Templates are optional. Use them to run the same plan for a different ticket.

- `/send-it save <name> [<ticket>]` saves the stored plan, approved or not, as a template. Each whole `<ticket>` in the plan becomes `{ticket}`. With no ticket, or a ticket not in the plan, ralph saves the plan as it is and tells you. Saving over a name replaces that template.
- `/send-it templates` lists the saved templates.
- `/send-it <ticket> <name>` fills the template with the ticket and stores it as the plan, not approved. ralph shows it like `/send-it status`. Type `/send-it go` to approve it.

Names and tickets use letters, digits and dashes. Only two words where the second is a saved template name use a template. Other text is instructions for a new plan.

Templates are in the chat's own store. Threads do not share them.

## Refusals

ralph refuses:

- a new plan, or a template fill, while an approved plan is active,
- a step with no exit criterion,
- a `/send-it go` for a plan whose hash was not shown last, unless the plan is stopped and its hash is unchanged, or a queued `/send-it go`,
- a tool that the approved plan does not allow, during a run. This includes a reply to a worker question in the turn that reads the report.

For the exact messages, see [ralph chat: /send-it](../contributing/ralph-chat.md#send-it).

## Verify a done report

A `worker_done` step can carry a `verify` command. When the worker reports `done`, ralph runs the command before it counts the step as met. `[chat] send_it_verify` sets what a failure does.

- `off`: ralph ignores `verify`. The `done` report meets the step.
- `observe` (default): ralph runs the command. If it fails, the step still counts as met. ralph writes one line to the chat log: `send-it: step N would block: verify failed: <detail>`.
- `enforce`: ralph runs the command. If it does not exit 0, the run stops with the check failure for that step.

Where the command runs:

- The command runs in the worktree of the worker that reported `done`. ralph finds it with one `git worktree list --porcelain` call and the branch of that worker.
- If ralph finds no worktree for that worker, the run stops as a check that could not start. ralph does not guess a directory.
- The check runs in the worker's worktree. If the worker was closed, the worktree is gone, and the run stops as `CheckNotStarted` even in `observe` mode.
- The command uses the existing watch timeout. A timeout counts as a failed command.

The mode is never stored in `run.toml`. A run that stops and resumes uses the mode in the config at the time of the resume. A resume that finds the worker already `done` verifies under that mode.
