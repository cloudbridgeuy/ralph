# ralph

```
┌─────────────────────────────────────────────────────────────┐
│                                                             │
│   ██████╗  █████╗ ██╗     ██████╗ ██╗  ██╗                  │
│   ██╔══██╗██╔══██╗██║     ██╔══██╗██║  ██║                  │
│   ██████╔╝███████║██║     ██████╔╝███████║                  │
│   ██╔══██╗██╔══██║██║     ██╔═══╝ ██╔══██║                  │
│   ██║  ██║██║  ██║███████╗██║     ██║  ██║                  │
│   ╚═╝  ╚═╝╚═╝  ╚═╝╚══════╝╚═╝     ╚═╝  ╚═╝                  │
│                                                             │
│   Claude chat with memory, workers, and rich rendering      │
│                                                             │
└─────────────────────────────────────────────────────────────┘
```

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust: 1.95.0+](https://img.shields.io/badge/Rust-1.95.0+-orange.svg)](https://www.rust-lang.org/)

---

<!-- ANCHOR: intro -->
**ralph** wraps `claude -p` with rich terminal rendering. Bare `ralph` opens one persistent chat whose memory is a compressed tree of summaries. From that chat, Claude can start background workers in their own git worktrees and watch long-running commands. `ralph ask` sends one prompt and stores only a usage row.
<!-- ANCHOR_END: intro -->

## Table of Contents

- [Features](#features)
- [Installation](#installation)
- [Quick Start](#quick-start)
- [Configuration](#configuration)
- [Documentation](#documentation)
- [Contributing](#contributing)
- [License](#license)

<!-- ANCHOR: start -->
## Features

- **Persistent chat** - Bare `ralph` runs `ralph chat`. One Claude process serves the chat, started with a compressed view of the chat so far, stored under `./.ralph` in the current directory. Chats from before this default live in `~/.ralph/chat`; keep using them with `--store ~/.ralph/chat`.
- **Compressed memory** - The chat log is summarized into a tree by a background nap pass. Claude opens details with the `zoom` and `recall` tools.
- **Background workers** - Claude starts, messages, and closes workers with `spawn_worker`, `reply`, and `close_worker`. Harnesses: `claude` (the default, a headless `claude -p` child), `cursor`, `opencode`, and `codex` (see [Codex workers](docs/configuration.md#codex---codex-workers)). Each worker gets its own git worktree. These tools come from `ralph chat-mcp`, which talks to the running chat over a Unix socket.
- **Inbox and watches** - Worker reports and finished `watch` commands land in the chat inbox. Read them with `/inbox`.
- **Threads** - `ralph chat --thread <name>` or `/thread open <name>` opens a side chat forked from main, optionally on its own `--model`; `ralph thread` lists, pulls, merges, parks, revives and drops threads ([guide](docs/guide/threads.md)).
- **send-it** - `/send-it <instructions>` turns a request into a plan of steps with exit criteria; after you approve it with `/send-it go`, the chat runs it with no input ([guide](docs/guide/send-it.md)).
- **Watch, schedule, hold** - `/watch` runs a command and reports when it ends, `/schedule` lists tasks the model armed, and `/hold` waits with no prompt for a matching report ([details](docs/contributing/ralph-chat.md#watches)).
- **Markdown and diagrams** - `/view <file.md>` renders a local file, in the chat, in a Rex pane (`[chat] view = "rex-pane"`) or in a floating Rex panel (`"rex-float"`), `/view --inline <file.md>` always renders in the chat, `ralph view <file.md>` shows one in a pager, and `/rerender [N]` reprints a stored reply at the current width; images and mermaid diagrams draw inline where the terminal shows images ([details](docs/contributing/ralph-chat.md#view)).
- **Usage and costs** - Every chat turn, nap, worker session and `ralph ask` call that reports usage writes a usage row; `/workers costs` totals them ([details](docs/contributing/ralph-chat.md#usage)).
- **Wire recording** - `ralph wire` is a local proxy that records harness-to-provider traffic; `ralph wire ls`, `show` and `diff` explain cost and cache misses ([details](docs/guide/ralph-wire.md)).
- **Status line** - Shows the chat mode (`HOLD`, `NAP`, `INBOX`, `WORK`, `IDLE`); colors are set under `[theme.status]`.
- **Chat input** - Multi-line editor with history, `$EDITOR` drafts, clipboard images, `!` shell cells, skills, and an opt-in vi mode (`[chat] edit_mode = "vi"`).
- **Single-shot ask** - `ralph ask` sends one prompt from an argument or stdin and stores only a usage row, not the prompt or reply.
- **Rich terminal output** - Syntax highlighting for code, diffs, and tool results, with built-in themes or custom `.tmTheme` files (`ralph themes`).

## Installation

```bash
git clone https://github.com/cloudbridgeuy/ralph.git
cd ralph
cargo install --locked --path crates/ralph --root ~/.local --force  # Install to ~/.local/bin
cargo install --locked --path crates/ralph --root /usr/local --force  # Custom prefix (binary in /usr/local/bin)
```

A source install is a dev build, so upgrading it needs `ralph upgrade --force`.

### Upgrade

`ralph upgrade` replaces the running binary with the latest published release:

1. Gets `https://api.github.com/repos/cloudbridgeuy/ralph/releases` without a token. Drafts, prereleases and tags that are not `vX.Y.Z` are ignored. The highest version is the latest.
2. Compares it with `ralph --version`. If the latest is not newer, it prints that ralph is up to date and exits 0.
3. Refuses a dev build (`-dev`, installed from source) unless `--force`. With `--force` it installs the latest release even when that is older than the dev build.
4. Picks the asset for the build's arch, OS and libc. musl builds and other platforms get an error: no musl asset is published.
5. Resolves the real path of the binary (symlinks followed) and creates a temp file in its directory. If the directory is not writable, it stops with the path before it downloads. For `/usr/local/bin` this usually means `sudo ralph upgrade`.
6. Downloads the archive and its `.sha256`, checks the digest, extracts `ralph` in memory, sets mode `755`, and renames the temp file over the binary.
7. Prints the release notes of every skipped release, newest first.

`--check` stops after step 3, prints the result and the notes, and downloads nothing. Without network, the command fails with `cannot reach GitHub` and changes nothing. Running chats and workers keep the old binary until they restart.

The first release with `ralph upgrade` must be installed by hand; v0.2.0 does not have the command.

### Requirements

- Rust 1.95.0 or later
- [Claude Code](https://github.com/anthropics/claude-code) (`claude` on `PATH`)
- git, for worker worktrees
- Per worker harness: the Cursor `agent` CLI for `cursor` workers, `opencode` for `opencode` workers

## Quick Start

1. **Chat**:

```bash
ralph
```

2. **Ask a single-shot question**:

```bash
ralph ask 'Explain this codebase'
```

3. **List syntax highlighting themes**:

```bash
ralph themes
```

<!-- ANCHOR_END: start -->

## Configuration

Ralph uses a TOML configuration file stored in platform-specific directories:

| Platform | Location                                          |
| -------- | ------------------------------------------------- |
| Linux    | `~/.config/ralph/config.toml`                     |
| macOS    | `~/Library/Application Support/ralph/config.toml` |
| Windows  | `%APPDATA%\ralph\config.toml`                     |

### Example Configuration

```toml
[theme]
name = "base16-ocean.dark"
no_background = false
```

### Configuration Precedence

1. CLI flags (e.g., `--theme "Solarized (dark)"`)
2. Environment variables (e.g., `RALPH_THEME`)
3. Config file (`config.toml`)
4. Default values

See [Configuration](docs/configuration.md) for complete documentation.

## Documentation

Read the [documentation site](https://cloudbridgeuy.github.io/ralph/), or its source in [docs/SUMMARY.md](docs/SUMMARY.md).

## Contributing

Contributions are welcome! Please see the [Development Guide](docs/development.md) for setup instructions.

```bash
# Build
cargo build

# Run tests
cargo test

# Run linter
cargo xtask lint

# Install locally for testing
cargo install --locked --path crates/ralph --root ~/.local --force
```

## License

MIT License - see [LICENSE](LICENSE) for details.

The bundled syntax grammars keep their own licences. Run `ralph licenses` to print their notices.
