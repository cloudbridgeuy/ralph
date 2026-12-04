# Rust CLI Project Structure Patterns

This document provides structured guidance for AI agents on organizing Rust CLI applications. These patterns promote maintainability, testability, and clear separation of concerns.

## Vendored crates outside the workspace

In ralph, `vendor/reedline` and `vendor/tiny_http` are excluded from the workspace. Workspace tooling skips them:

- `cargo fmt`, `cargo clippy`, and the `cargo xtask lint` checks do not cover vendor code.
- `cargo test --workspace` does not run the vendor tests.

Local patch in `vendor/tiny_http`: `Server::from_listener_with_timeouts` sets a read and write timeout on every accepted socket (GUZ-1755).

Local patch in `vendor/tiny_http`: the `EqualReader` drop drain reads through a fixed 8 KiB buffer, so a huge declared `Content-Length` allocates nothing large (GUZ-1755).
The same drain stops after 64 KiB drained or 2 s since it started, checked between reads, so a slow body cannot hold the handler thread.

Local patch in `vendor/tiny_http`: the `EqualReader` read and drain counters use `saturating_sub`, so a reader that returns more bytes than asked cannot underflow (GUZ-1851).

Local patch in `vendor/tiny_http`: `Timeouts.header` sets a total deadline for the request line and headers. The clock starts at the first request-line byte of each request. A read past the deadline fails with `TimedOut`, so the client gets 408 and a close. `None` keeps the old behaviour (GUZ-1851).

Local patch in `vendor/tiny_http`: `Request::respond_and_close(response, after_write)` writes and flushes the response, then shuts down both directions of the socket. The body drain then reads end of file at once, and the client thread ends the connection. `respond` and `respond_then` do not change. Risk: if the client is still sending, the close can send a TCP reset, and the client may see the reset instead of the response (GUZ-1851).

Local patch in `vendor/tiny_http`: a failed socket clone drops the connection and logs a warning. It does not panic. Each plain connection uses 3 file descriptors. Every accept error waits 50 ms and retries until close (GUZ-1918).
A failed `set_timeouts` drops only that connection and logs a warning (GUZ-1930).

Local patch in `vendor/tiny_http`: `Request::respond_then` writes and flushes the response, then runs a caller hook, and only then drops the request, which drains the unread body. `respond` calls it with a no-op hook. The hook runs on a write error too (GUZ-1851).

Local patch in `vendor/tiny_http`: the accept-error log, the clone-failure log and the `set_timeouts` failure log all use the pure `record_failure`. Each has its own streak. Each streak resets when its own step succeeds on the next connection. A streak logs its first failure and every 100th. The streak wraps from `u32::MAX` to 1, so the log never goes silent (GUZ-1930).

Local patch in `vendor/tiny_http`: a dropped notify channel does not panic. `NotifyOnDrop` and `Request` drop ignore a failed send. The HTTPS loop ends on a failed receive (GUZ-1930).

## Splitting Large Modules

When a module exceeds ~500-1000 lines, split it into a directory structure for better maintainability and LLM parsing. This pattern is used for `startup/`, `stream_processor/`, and `ralph_server`'s `subprocess/` modules.

**When to split:**
- File exceeds 500-1000 lines
- Multiple distinct functional areas exist
- Testing becomes unwieldy

**Directory structure pattern:**

```
module_name/
├── mod.rs              # Module declarations + public API re-exports
├── types.rs            # Shared types, constants, error enums
├── core_function_a.rs  # Primary functionality
├── core_function_b.rs  # Related functionality
├── helpers.rs          # Internal utilities (if needed)
└── tests.rs            # All tests for the module
```

**mod.rs pattern:**

```rust
//! Module documentation explaining purpose and composition.

mod core_function_a;
mod core_function_b;
mod types;

#[cfg(test)]
mod tests;

// Re-export public API only
pub use core_function_a::function_a;
pub use core_function_b::function_b;
pub use types::{TypeA, TypeB, ModuleError};
```

**Key principles:**

1. **Minimal mod.rs**: Only module declarations and re-exports (~25-35 lines)
2. **Types centralized**: All shared types in `types.rs`, imported via `super::types`
3. **Single responsibility**: Each file handles one aspect of functionality
4. **Tests consolidated**: All tests in `tests.rs` using `use super::*`
5. **Internal visibility**: Helper functions use `pub(super)` for module-internal sharing
6. **Target size**: Each file under 300-400 lines

**Example (subprocess module):**

```
subprocess/
├── mod.rs              # 34 lines - declarations + re-exports
├── types.rs            # 61 lines - SubprocessResult, SubprocessError
├── basic.rs            # 106 lines - invoke_subprocess
├── streaming.rs        # 135 lines - invoke_subprocess_with_stream_processing
├── timeout.rs          # 213 lines - invoke_subprocess_with_timeout
├── themed.rs           # 202 lines - invoke_subprocess_with_theme
├── spinner.rs          # 304 lines - invoke_subprocess_with_spinner
└── tests.rs            # 119 lines - all 11 tests
```

## Key Principles for AI Agents

7. **Workspace dependencies**: Define versions once in workspace root, reference with `.workspace = true`.
