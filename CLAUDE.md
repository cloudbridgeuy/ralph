# CLAUDE.md

Install: `cargo install --locked --path crates/ralph --root ~/.local --force`

## What ralph Is

[Memory](docs/guide/memory.md) is the central idea of ralph. The terminal chat keeps the original messages and builds a tree of summaries so a fresh Claude process can continue the conversation and look up details.

[User guide](docs/SUMMARY.md) · [CLI reference](docs/cli-reference.md)

## Rules

1. **Functional Core - Imperative Shell**: pure business logic in core modules, with no I/O or external state. The shell does I/O and calls the core.
2. **Progressive Disclosure**: overview here, detail in `docs/context/`. Do not duplicate.
3. **Follow Existing Patterns**: consistency beats novelty.
4. **No Dead Code**: if code is not called, delete it.
5. **Tests**: no `#[serial]`/serial_test and no global-state mutation (environment variables, current directory). Prefer unit tests on pure functions.

`cargo xtask lint` enforces: formatting, clippy (max 5 arguments, no `.unwrap()`/`.expect()`, a reason on every `allow`, no global-state setters), tests, file length, the serial_test ban, core purity, doc index, paths and symbols, and typos at the version CI pins. Run it before each commit; `cargo xtask lint --install-hooks` adds the pre-commit hook.

## Docs
- For a live development check on any harness, include “Read skills/verify/SKILL.md from your worktree root and follow it for this ticket.” in the worker task.

- [ralph chat](docs/context/ralph-chat.md) - turn loop, nap, MCP tools, approvals, repo and lane
- [Headless workers](docs/context/headless-workers.md) - hosts, permissions, per-harness hosting, report protocol
- [ralph serve](docs/context/ralph-serve.md) - socket, turns, `/send-it`, limits ([user guide](docs/guide/ralph-serve.md))
- [ralph web](docs/context/ralph-web.md) - token, bind, redaction limits, server limits, contract tests
- [ralph wire](docs/context/ralph-wire.md) - recording proxy behaviour
- [Worker leftovers](docs/context/worker-leftovers.md) - what close cleans up
- [Stream processor](docs/context/stream-processor-architecture.md) - adding a tool, code frames, turn events, pills
- [Release process](docs/context/release-process.md) - runner pin, asset contract
- [Mutation testing](docs/context/mutation-testing.md) - local runs, survivor ledger

## Glossary

| Term | Definition |
| --- | --- |
| **ralph** | Main binary crate, the CLI application |
| **nap** | Background summary pass that compresses the chat memory tree |
| **harness** | The agent CLI a chat or worker runs on: claude, agy, ... |
| **slot** | One harness's `ChatBackend` impl that plugs into the shared chat seam ([details](docs/contributing/ralph-chat.md#harness-slots)) |
