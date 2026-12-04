# Rust CLI Environment Variable and Configuration Patterns

This document provides patterns for handling environment variables and configuration in Rust CLI applications. Use these patterns when implementing configuration loading, CLI argument parsing, or environment-based settings.

## Configuration Precedence

Standard precedence order from highest to lowest priority:

1. **CLI arguments** - Explicit user intent for this invocation
2. **Environment variables** - Session or deployment configuration
3. **Config files** - Persistent user preferences
4. **Hardcoded defaults** - Sensible fallbacks

## Naming Conventions

Follow these conventions for environment variable names:

- **Case**: SCREAMING_SNAKE_CASE
- **Prefix**: Use app or service name to avoid collisions
- **Grouping**: Group related variables with common prefixes

```rust
// Good: Prefixed and grouped
const ENV_MYAPP_BASE_URL: &str = "MYAPP_BASE_URL";
const ENV_MYAPP_API_TOKEN: &str = "MYAPP_API_TOKEN";
const ENV_MYAPP_TIMEOUT: &str = "MYAPP_TIMEOUT";

// Good: Database configuration grouped
const ENV_DB_HOST: &str = "MYAPP_DB_HOST";
const ENV_DB_PORT: &str = "MYAPP_DB_PORT";
const ENV_DB_USER: &str = "MYAPP_DB_USER";
const ENV_DB_PASSWORD: &str = "MYAPP_DB_PASSWORD";
```

Define constants to avoid typos and enable refactoring:

```rust
mod env_vars {
    pub const BASE_URL: &str = "MYAPP_BASE_URL";
    pub const API_TOKEN: &str = "MYAPP_API_TOKEN";
}

// Usage
let url = std::env::var(env_vars::BASE_URL)?;
```
