# Feature tour

One short stop for each thing ralph does. Each stop gives the purpose, the command to try,
and the page to read next.

## Persistent chat

Bare `ralph` runs `ralph chat`: one long chat with one Claude process. The chat is stored
under `./.ralph` in the current directory. Chats from before this default live in
`~/.ralph/chat`; keep using them with `--store ~/.ralph/chat`.

```bash
ralph
ralph chat --store ~/.ralph/chat
```

See also: [Chat session](guide/session.md), [CLI reference](cli-reference.md),
[Slash commands](slash-commands.md).

## Compressed memory

A background nap pass summarizes the chat log into a tree. The model starts each turn
with a compressed view and opens details with its `zoom` and `recall` tools. You can read
the same memory.

```text
/read 16-40
/zoom 4-7
/recall timeout
/search GUZ-709
```

See also: [Slash commands: Memory](slash-commands.md#memory).

## Background workers

The model starts, messages and closes workers with `spawn_worker`, `reply` and
`close_worker`. Each worker gets its own git worktree. Harnesses: `claude` (the default, a
headless `claude -p` child), `agy`, `cursor`, `opencode` and `codex`. These tools come from
`ralph chat-mcp`, which talks to the running chat over a Unix socket.

```text
/workers
/nudge w1
@w1 rebase first
```

See also: [Workers](guide/workers.md), [Inspecting](guide/inspecting.md),
[Headless workers](guide/headless-workers.md),
[Codex workers](configuration.md#codex---codex-workers).

## Inbox and watches

Worker reports and finished watch commands land in the chat inbox. `/inbox` sends unread
reports to the model.

```text
/inbox
/inbox list
```

See also: [Workers: inbox commands](guide/workers.md#inbox-commands),
[Slash commands: /inbox](slash-commands.md#inbox).

## Watch, schedule, hold

`/watch` runs a command and reports when it ends. `/schedule` lists the tasks the model
armed. `/hold` waits, with no prompt, for a matching report.

```text
/watch start make -- fix
/schedule cancel 3
/hold w1
```

See also: [Waiting](guide/waiting.md),
[Slash commands: /watch](slash-commands.md#watch).

## Threads

A thread is a side chat forked from main, optionally on its own `--model`. `ralph thread`
lists, pulls, merges, parks, revives and drops threads.

```bash
ralph chat --thread spike
ralph thread ls
```

See also: [Threads](guide/threads.md).

## send-it

`/send-it <instructions>` turns a request into a plan of steps with exit criteria. After
you approve it with `/send-it go`, the chat runs it with no input.

```text
/send-it add the owed tests
/send-it go
```

See also: [send-it](guide/send-it.md).

## Markdown and diagrams

`/view <file.md>` renders a local file, in the chat or in a Rex pane. `/rerender [N]` prints a
stored reply again. Images and mermaid diagrams draw inline where the terminal shows images.

```text
/view plan.md
/rerender 2
```

See also: [Viewing](guide/viewing.md), [Slash commands: /view](slash-commands.md#view),
[CLI reference: ralph view](cli-reference.md#ralph-view).

## Usage and costs

Every chat turn, nap, worker session and `ralph ask` call that reports usage writes a
usage row. `/workers costs` totals them, and `ralph usage` reports on the ledger.

```text
/workers costs
```

See also: [Inspecting: costs](guide/inspecting.md#costs), [CLI reference](cli-reference.md).

## Single-shot ask

`ralph ask` sends one prompt from an argument or stdin. It stores only a usage row, not the
prompt or the reply.

```bash
ralph ask 'Explain the last commit'
```

See also: [ralph ask](guide/ralph-ask.md).

## Wire recording

`ralph wire` is a local proxy that records harness-to-provider traffic. `ralph wire ls`,
`show` and `diff` explain cost and cache misses.

```bash
ralph wire ls
```

See also: [ralph wire](guide/ralph-wire.md).

## Long-lived chat server

`ralph serve --store <DIR>` keeps a chat store and its open threads alive in the foreground
on a private Unix socket, so workers, watches and schedules survive closing terminals and
several `ralph chat --connect` clients can attach locally or over SSH.

```bash
ralph serve --store ./.ralph
ralph chat --connect "$(ralph serve --store ./.ralph --print-socket)"
```

See also: [ralph serve](guide/ralph-serve.md).

## Web view

`ralph web` serves a web shell and a local HTTP API for a chat store on 127.0.0.1.
`--tailscale` also serves them on the Tailscale address of the machine.

```bash
ralph web --port 8080
```

See also: [ralph web](guide/ralph-web.md).

## Spec UI

Fenced `spec` blocks render structured cards, tables, progress bars, sparklines and callouts in
the terminal and through `POST /api/render`. Opt in with the copy-ready `SKILL.md` snippet.

```bash
ralph view report.md
```

See also: [Spec UI](guide/spec-ui.md).

## Status line

The status line shows the chat mode (`HOLD`, `NAP`, `INBOX`, `WORK`, `IDLE`). Set its
colors under `[theme.status]`.

```text
/help status
```

See also: [Status bar](status-bar.md), [Configuration](configuration.md).

## Chat input

The prompt is a multi-line editor with history, `$EDITOR` drafts, clipboard images, `!`
shell cells and skills. Vi mode is opt-in with `[chat] edit_mode = "vi"`.

```text
/help keys
/help cells
```

See also: [Keys](keys.md), [Configuration](configuration.md).

## Rich terminal output

ralph highlights code, diffs and tool results with built-in themes or custom `.tmTheme`
files.

```bash
ralph themes
```

See also: [Configuration](configuration.md).
