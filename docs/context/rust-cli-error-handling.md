# Rust CLI Error Handling Patterns

Typed `thiserror` enums in modules, `Box<dyn std::error::Error>` in command handlers, `ExitCode` in `main`.

## Module Errors with thiserror

Each module defines its own enum. `#[from]` enables `?` conversion.

```rust
// crates/ralph_server/src/subprocess/types.rs
#[derive(Debug, thiserror::Error)]
pub enum SubprocessError {
    #[error("Failed to spawn subprocess: {0}")]
    SpawnFailed(#[from] io::Error),
    #[error("Subprocess terminated by signal")]
    Signaled,
    // ...
}
```
