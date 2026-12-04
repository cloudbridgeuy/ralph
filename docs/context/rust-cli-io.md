# Rust CLI I/O Patterns

This document provides structured guidance for AI agents implementing stdin/stdout/stderr patterns in Rust CLI applications. These patterns are generic and applicable to any Rust CLI project.

## Stderr for Diagnostics

Use stderr for all non-data output: logs, progress, errors, and metadata. This keeps stdout clean for actual program output that can be piped.

```rust
// Logs and diagnostics go to stderr
eprintln!("Processing {} files...", count);
eprintln!("[INFO] Connection established");
eprintln!("[ERROR] Failed to parse config: {}", err);

// Only actual data goes to stdout
println!("{}", result);
```

When to use stderr:
- Error messages and warnings
- Progress updates and status information
- Debug and verbose output
- Metadata about the operation
- Any output that is not the "result" of the command
