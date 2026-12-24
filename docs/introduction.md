<div class="cover">

# One chat. *Many workers.* {#ralph}

**ralph** keeps one Claude chat open in your terminal. It summarizes the chat as you go. Search past messages or send work to background agents in separate Git worktrees.

<div class="actions">

[Install ralph](#installation) [Take the tour](tour.md)

</div>

<p class="art"><img src="images/terminal.svg" alt="" width="500" height="360"></p>

</div>

<div class="steps">

## Installation

{{#include ../README.md:requirements}}

```bash
{{#include ../README.md:45:47}}
```

Add `~/.local/bin` to your `PATH`. For a system-wide install, replace `--root ~/.local` with `--root /usr/local`.

{{#include ../README.md:source-build}}

{{#include ../README.md:quick-start}}

## Explore ralph

Try the [feature tour](tour.md) or type `/help` inside the chat.

</div>

<div class="lanes">
<div class="lane">

### Start here

- [Feature tour](tour.md) One short stop for each thing ralph does.
- [Chat session](guide/session.md) What chat prints at start, the reply it suggests, and when it restarts Claude.
- [Keys](keys.md) Keys at the prompt, during a turn and in the queue editor.

</div>
<div class="lane">

### Reference

- [CLI reference](cli-reference.md) Look up shell commands and options.
- [Slash commands](slash-commands.md) The `/help` screen and the forms of each command.
- [Status bar](status-bar.md) The mode block and the process cell.
- [Configuration](configuration.md) File locations, options and precedence.

</div>
<div class="lane guides">

### Guides

- [Workers](guide/workers.md) Talk to background workers, read their reports, and answer what they ask.
- [Waiting](guide/waiting.md) Queue messages during a turn, hold for a report, watch a command, and run tasks later.
- [Viewing](guide/viewing.md) Show a markdown file, print a reply again, and see images and diagrams in the chat.
- [Inspecting](guide/inspecting.md) See what changed, which workers run, what they cost, and what is open.
- [Threads](guide/threads.md) A named side chat forked from the main chat, for one topic.
- [send-it](guide/send-it.md) Run an approved plan of numbered steps with no input from you.
- [Headless workers](guide/headless-workers.md) Worker hosting and chat-owned lifetimes.
- [ralph serve](guide/ralph-serve.md) Keep one chat store and its open threads running in a long-lived process.
- [ralph web](guide/ralph-web.md) A web shell and a local HTTP API for a chat store.
- [ralph wire](guide/ralph-wire.md) A local proxy that records harness-to-provider traffic.
- [Spec UI](guide/spec-ui.md) Structured cards, tables and callouts from fenced `spec` blocks.

</div>
</div>

## Upgrade

{{#include ../README.md:upgrade}}
