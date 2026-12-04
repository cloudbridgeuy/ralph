# CLAUDE.md

Install: `cargo install --locked --path crates/ralph --root ~/.local --force`

## What ralph Is

ralph wraps `claude -p` with rich terminal rendering. Commands: [user guide](docs/guide/README.md) and [CLI reference](docs/cli-reference.md).

## Rules

1. **Functional Core - Imperative Shell**: pure business logic in core modules, with no I/O or external state. The shell does I/O and calls the core.
2. **Progressive Disclosure**: overview here, detail in `docs/context/`. Do not duplicate.
3. **Follow Existing Patterns**: consistency beats novelty.
4. **No Dead Code**: if code is not called, delete it.
5. **Tests**: no `#[serial]`/serial_test and no global-state mutation (environment variables, current directory). Prefer unit tests on pure functions.

`cargo xtask lint` enforces: formatting, clippy (max 5 arguments, no `.unwrap()`/`.expect()`, a reason on every `allow`, no global-state setters), tests, file length, the serial_test ban, core purity, and doc index, paths and symbols. Run it before each commit; `cargo xtask lint --install-hooks` adds the pre-commit hook.

## Docs

- [ralph chat](docs/context/ralph-chat.md) - turn loop, nap, MCP tools, approvals, repo and lane
- [Headless workers](docs/context/headless-workers.md) - hosts, permissions, per-harness hosting, report protocol
- [ralph serve](docs/context/ralph-serve.md) - socket, turns, `/send-it`, limits
- [ralph web](docs/context/ralph-web.md) - token, bind, redaction limits, server limits, contract tests
- [ralph wire](docs/context/ralph-wire.md) - recording proxy behaviour
- [Worker leftovers](docs/context/worker-leftovers.md) - what close cleans up
- [Stream processor](docs/context/stream-processor-architecture.md) - adding a tool, code frames, turn events, pills
- [Release process](docs/context/release-process.md) - runner pin, asset contract
- [Mutation testing](docs/context/mutation-testing.md) - local runs, survivor ledger
- [Git workflow](docs/context/git-workflow.md) - semantic commits, two-phase workflow
- [Error handling](docs/context/rust-cli-error-handling.md) - thiserror enums
- [Serde](docs/context/rust-cli-serde.md) - API and output type separation
- [I/O](docs/context/rust-cli-io.md) - stdout and stderr
- [Env config](docs/context/rust-cli-env-config.md) - precedence, variable names
- [Project structure](docs/context/rust-cli-project-structure.md) - vendored crates, splitting modules

## Glossary

| Term | Definition |
| --- | --- |
| **ralph** | Main binary crate, the CLI application |
| **nap** | Background summary pass that compresses the chat memory tree |
| **harness** | The agent CLI a chat or worker runs on: claude, agy, ... |
| **slot** | One harness's `ChatBackend` impl that plugs into the shared chat seam ([details](docs/guide/ralph-chat.md#harness-slots)) |
