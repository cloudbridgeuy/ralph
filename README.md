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
│   The chat that remembers.                                  │
│                                                             │
└─────────────────────────────────────────────────────────────┘
```

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust: 1.95.0+](https://img.shields.io/badge/Rust-1.95.0+-orange.svg)](https://www.rust-lang.org/)

---

<!-- ANCHOR: intro -->
**ralph** is a terminal chat that remembers. It saves your conversations on disk and builds a tree of summaries so Claude can pick up where it left off and look up the original messages. Open a [thread](docs/guide/threads.md) to explore a side question or send work to [background workers](docs/guide/workers.md) that report back to the chat. See [Memory](docs/guide/memory.md) for how it works.
<!-- ANCHOR_END: intro -->

## Table of Contents

- [Features](#features)
- [Installation](#installation)
- [Quick Start](#quick-start)
- [Configuration](#configuration)
- [Documentation](#documentation)
- [Contributing](#contributing)
- [License](#license)

## Features

See the [feature tour](docs/tour.md): one short stop for each thing ralph does.

<!-- ANCHOR: start -->
## Installation

<!-- ANCHOR: install -->
```bash
git clone https://github.com/cloudbridgeuy/ralph.git
cd ralph
cargo install --locked --path crates/ralph --root ~/.local --force
```
<!-- ANCHOR_END: install -->

For a system-wide install, replace `--root ~/.local` with `--root /usr/local` to put the binary in `/usr/local/bin`.

<!-- ANCHOR: source-build -->
A source install is a dev build, so upgrading it needs `ralph upgrade --force`.
<!-- ANCHOR_END: source-build -->

### Upgrade

<!-- ANCHOR: upgrade -->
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
<!-- ANCHOR_END: upgrade -->

<!-- ANCHOR: requirements -->
### Requirements

- Rust 1.95.0 or later
- [Claude Code](https://github.com/anthropics/claude-code) (`claude` on `PATH`)
- git, for worker worktrees
- Per worker harness: the Cursor `agent` CLI for `cursor` workers, `opencode` for `opencode` workers
<!-- ANCHOR_END: requirements -->

<!-- ANCHOR: quick-start -->
## Quick Start

1. **Chat**:

```bash
ralph
```

2. **List syntax highlighting themes**:

```bash
ralph themes
```
<!-- ANCHOR_END: quick-start -->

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

Read the [documentation site](https://cloudbridgeuy.github.io/ralph/), or its source in [docs/SUMMARY.md](docs/SUMMARY.md). For long-lived chats and multi-client or SSH-forwarded sessions, see the [ralph serve guide](docs/guide/ralph-serve.md).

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
