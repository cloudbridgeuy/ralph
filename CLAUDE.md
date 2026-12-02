# CLAUDE.md

## Quick Reference

### Installation

```bash
cargo install --locked --path crates/ralph --root ~/.local --force  # Install to ~/.local/bin
cargo install --locked --path crates/ralph --root /usr/local --force  # Custom prefix (binary in /usr/local/bin)
```

## What ralph Is

ralph wraps `claude -p` with rich terminal rendering. Commands:

- `ralph` / `ralph chat` - persistent chat with a compressed memory tree ([details](docs/context/ralph-chat.md))
- `ralph chat history <read|zoom|recall|search|stats|decay> …` - print the chat memory as the model's tools see it, report how they were used, or test whether compression hides old decisions; no model, no turn ([details](docs/context/ralph-chat.md#history-commands), [decay](docs/context/chat-decay.md))
- `ralph chat --thread <name> [--new] [--model <m>]` / `ralph thread <ls|log|drop|merge [--view]|park|revive|pull>` - named side chats forked from main, with stable `t<n>` ids and free-form reusable names; in a chat, `/thread <ls|open <name> [--new] [--auto-merge|--auto-drop] [--model <m>] (new Rex block)|switch <name>|main|merge <name> [--view]|park <name>|revive <name>|drop <name>|pull <name>|close [--merge|--drop]>` mirrors the CLI (`close` has no shell command; it runs inside a thread, quits ralph and has main ask to merge or drop it); `log` prints main and its threads as a unicode graph with no model and no cost ([details](docs/context/ralph-chat.md#threads), [log](docs/context/threads.md#thread-log))
- `/send-it <instructions>` / `/send-it <status|edit|go|off|save|templates>` - in a chat, run an approved plan of steps with exit criteria and no input ([details](docs/context/send-it.md))
- `/stage` / `/stage <raw|add|done|edit> …` - in a chat, print or change the stage: open items sent with the user turn, plus worker, watch, schedule and inbox facts; no model turn ([details](docs/context/ralph-chat.md#stage))
- `@<id> <text>` - in a chat, send `<text>` to worker `<id>` as written, with no model turn and no cost ([details](docs/context/ralph-chat.md#id-text))
- `ralph inbox post --store <DIR> --from <SOURCE> <FILE|->` - deliver a text report from an outside program to a chat inbox ([details](docs/context/ralph-chat.md#external-reports))
- `ralph ask` - single-shot prompt; stores only a usage row ([details](docs/context/ralph-ask.md))
- `ralph usage [daily|by <DIM>|cache]` - read-only cost reports from the usage ledger, as text or a PNG chart ([details](docs/context/ralph-chat.md#ralph-usage))
- `ralph wire` - local proxy that records harness-to-provider traffic; `wire ls`/`wire show`/`wire diff`/`wire sessions` inspect it ([details](docs/context/ralph-wire.md))
- `ralph web [--store <DIR>] [--port <N>] [--tailscale]` - local HTTP API on 127.0.0.1 (`--tailscale` adds a dual bind to the tailnet IP; `[web] port` fixes the port) behind a per-run token; serves the embedded shell, `/tokens.css`, `GET /catalogue`, `GET /api/health` and the read-only `GET /api/workers`, `/api/schedules` and `/api/watches` (metadata rows only) ([details](docs/context/ralph-web.md))
- `cargo xtask shots <list|diff|compare|approve|seed|run|check>` - local-only screenshot check of the `ralph web` shell against baselines outside the repo; not in CI ([details](docs/context/ralph-web.md#screenshot-check-shots))
- `ralph config <check|show> [--store <DIR>]` - check `config.toml` for errors, or print the merged config with each value's source ([CLI reference](docs/cli-reference.md#ralph-config))
- `ralph worker verify <agy|cursor|codex|claude|opencode|claude-tmux> [--live]` - check an installed worker agent against the local spec ([details](docs/context/headless-workers.md#verify-an-agent-version))
- `ralph upgrade [--check] [--force]` - install the latest GitHub release over the running binary ([details](docs/context/release-process.md#upgrade-an-install))
- `ralph view <FILE> [--store <DIR>]` - show a markdown file with chat rendering, in a pager ([CLI reference](docs/cli-reference.md#ralph-view))
- `ralph themes` - list syntax highlighting themes ([CLI reference](docs/cli-reference.md))
- `ralph licenses` - print the licence notices of the bundled syntax grammars and fonts ([CLI reference](docs/cli-reference.md#ralph-licenses))

## Unnegotiables

These principles are non-negotiable when working on this codebase:

1. **No Dead Code**: Remove unused code immediately. This applies to both Rust and TypeScript. If code is not called, delete it.

2. **Functional Core - Imperative Shell**: Follow this pattern strictly. Pure business logic in core modules, I/O operations in shell. See the dedicated section below for details.

3. **Progressive Disclosure**: Keep documentation layered. High-level overview in CLAUDE.md, detailed docs in `docs/context/` files. Don't duplicate information.

4. **Follow Existing Patterns**: When implementing features, use patterns already established in the codebase. Don't invent new approaches when existing ones work. Consistency trumps novelty.

5. **No .unwrap() or .expect() in Production Code**: Use proper error handling with `?` operator and Result/Option combinators. Test code may use `.unwrap()` for brevity. Any intentional exception must use `#[allow(..., reason = "...")]` to explain the invariant.

6. **Maximum 5 Function Arguments**: Functions with more than 5 arguments must use config/options structs. This is enforced by `clippy::too_many_arguments` with threshold 5 (see `clippy.toml`). Test code may have exceptions where it makes tests clearer.

7. **No Serial or Integration Tests**: Tests must not use `#[serial]` or modify global state (environment variables, current directory). Integration tests that spawn subprocesses or require sequential execution are not permitted. Prefer unit tests on pure functions.

8. **Code Formatting**: All code must be formatted with `cargo fmt`. Run `cargo xtask lint` before committing to ensure formatting compliance. Install git hooks with `cargo xtask lint --install-hooks` for automatic pre-commit formatting checks.

**Example - Refactoring too many arguments:**

```rust
// Before: 6 arguments - violation!
fn invoke_with_recovery(
    command: &str,
    max_attempts: usize,
    timeout_secs: u64,
    iteration: usize,
    theme_config: Option<&ThemeConfig>,
    session_elapsed_ms: u64,
) -> Result<SubprocessResult, Error> { ... }

// After: 1 argument - config struct
struct InvocationConfig<'a> {
    command: &'a str,
    max_attempts: usize,
    timeout_secs: u64,
    iteration: usize,
    theme_config: Option<&'a ThemeConfig>,
    session_elapsed_ms: u64,
}

fn invoke_with_recovery(config: &InvocationConfig) -> Result<SubprocessResult, Error> { ... }
```

## Functional Core - Imperative Shell

We advocate the use of this pattern when writing code for this repo.

The pattern is based on separating code into two distinct layers:

**Functional Core**: Pure, testable business logic free of side effects (no I/O, no external state mutations). It operates only on the data it's given.

**Imperative Shell**: Responsible for side effects like database calls, network requests, and sending emails. It uses the functional core to perform business logic.

### Example Transformation

**Before (mixed logic and side effects):**

```rust
async fn send_user_expiry_emails(db: &Database, email_service: &EmailService) -> Result<()> {
    let users = db.get_users().await?;

    for user in users {
        if user.subscription_end_date > Utc::now() {
            continue;
        }
        if user.is_free_trial {
            continue;
        }

        email_service
            .send(
                &user.email,
                &format!("Your account has expired {}.", user.name),
            )
            .await?;
    }

    Ok(())
}
```

**After (separated):**

**Functional Core:**

```rust
// Pure filtering logic - no side effects
fn get_expired_users(users: &[User], cutoff: DateTime<Utc>) -> Vec<&User> {
    users
        .iter()
        .filter(|user| user.subscription_end_date <= cutoff)
        .filter(|user| !user.is_free_trial)
        .collect()
}

// Pure email generation - no side effects
fn generate_expiry_emails(users: &[&User]) -> Vec<Email> {
    users
        .iter()
        .map(|user| Email {
            to: user.email.clone(),
            subject: "Account Expired".to_string(),
            body: format!("Your account has expired {}.", user.name),
        })
        .collect()
}
```

**Imperative Shell:**

```rust
// Orchestrates I/O operations using pure functions
async fn send_user_expiry_emails(db: &Database, email_service: &EmailService) -> Result<()> {
    let users = db.get_users().await?;
    let expired = get_expired_users(&users, Utc::now());
    let emails = generate_expiry_emails(&expired);
    email_service.bulk_send(&emails).await?;
    Ok(())
}
```

### Benefits

- **More testable**: Core logic can be tested in isolation without mocking I/O
- **More maintainable**: Pure functions are easier to reason about and modify
- **More reusable**: Business logic (e.g., `getExpiredUsers`) can be reused for other features like reminder emails
- **More adaptable**: Imperative shell can be swapped out (e.g., change from email to SMS) without touching core logic

## Progressive Disclosure

Detailed documentation is kept in dedicated files. Consult these when working on related features.

- [Clap CLI Patterns](docs/context/rust-cli-clap.md) - Command routing, subcommands, arguments, and derive macros
- [Error Handling](docs/context/rust-cli-error-handling.md) - thiserror enums, Box<dyn Error> handlers, ExitCode in main
- [Serde Serialization](docs/context/rust-cli-serde.md) - JSON serialization, field attributes, and API type patterns
- [I/O Patterns](docs/context/rust-cli-io.md) - stdin/stdout handling, terminal detection, async I/O
- [Environment Configuration](docs/context/rust-cli-env-config.md) - Env vars, secrets, config precedence
- [Project Structure](docs/context/rust-cli-project-structure.md) - Workspace setup, xtask, module organization
- [Stream Processor Architecture](docs/context/stream-processor-architecture.md) - core StreamCollector, BlockRenderer, output blocks, block-buffered prose, table enhancement
- [Git Workflow](docs/context/git-workflow.md) - Semantic commits, git history usage, Progressive Disclosure pattern
- [ralph ask Command](docs/context/ralph-ask.md) - Single-shot prompts, prompt sources, permission modes
- [ralph chat Command](docs/context/ralph-chat.md) - Bare `ralph` default, turn loop, compressed memory tree, nap, chat-mcp tools, backends and capabilities, and storage
- [Chat Decay Check](docs/context/chat-decay.md) - `ralph chat history decay`: anchors, token survival by summary depth, search and recall reach, pointers, approximate era split
- [Threads Guide](docs/context/threads.md) - Task-first how-to: open, pull, merge, park, revive and drop threads, and the refusals
- [send-it Guide](docs/context/send-it.md) - Task-first how-to: propose, review and approve a run plan, exit criteria, caps, allowed actions, stops and templates
- [ralph wire Command](docs/context/ralph-wire.md) - Recording proxy, storage layout, live rows, `ls`/`sessions`, chat usage
- [ralph serve Command](docs/context/ralph-serve.md) - Hidden experimental serve: store gate, CHAT lease, private socket, sessions, turns and thread ops over frames, stop
- [ralph web Command](docs/context/ralph-web.md) - Local HTTP API: per-run token, loopback-only bind policy, Host check, routes, store, shutdown
- [ralph web audit](docs/context/ralph-web-audit.md) - Vercel web interface guidelines audit of ralph web: rule map, measured causes, fixed, deferred and not-applicable findings
- [Release Process](docs/context/release-process.md) - `cargo xtask release`, release workflow, asset contract, `ralph upgrade`, version scheme
- [Mutation Testing](docs/context/mutation-testing.md) - cargo-mutants setup, pure scope, local runs, survivor ledger, CI status

## Glossary

Terms that only make sense in the context of the project should be defined in this table for easy access.

| Term      | Definition                                   |
| --------- | -------------------------------------------- |
| **ralph** | Main binary crate - the main cli application |
| **nap** | Background summary pass that compresses the chat memory tree |
| **harness** | The agent CLI a chat or worker runs on: claude, agy, ... |
| **slot** | One harness's `ChatBackend` impl that plugs into the shared chat seam ([details](docs/context/ralph-chat.md#harness-slots)) |
