# Rust Serde Patterns for CLI Applications

This document provides guidance on using serde for serialization/deserialization in Rust CLI applications. These patterns apply to JSON config files, API responses, and CLI output formatting.

## Type Separation Pattern

Separate API types from domain types following the Functional Core - Imperative Shell pattern.

### API Response Types (Deserialize Only)

Define types that match external API structures exactly:

```rust
use serde::Deserialize;

/// Raw API response - matches external JSON structure exactly
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiUserResponse {
    pub user_id: String,
    pub display_name: String,
    pub email_address: Option<String>,
    pub created_at: String,
    pub is_active: bool,
    pub role_ids: Vec<i32>,
}
```

### Domain Output Types (Serialize Only)

Define types optimized for CLI output:

```rust
use serde::Serialize;

/// Domain type - optimized for CLI output
#[derive(Serialize)]
pub struct User {
    pub id: String,
    pub name: String,
    
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    
    pub active: bool,
    pub role_count: usize,
}
```

### Pure Transformation Functions

Convert between types with pure functions (no I/O):

```rust
/// Pure transformation - no side effects, easily testable
pub fn api_response_to_user(response: ApiUserResponse) -> User {
    User {
        id: response.user_id,
        name: response.display_name,
        email: response.email_address,
        active: response.is_active,
        role_count: response.role_ids.len(),
    }
}

/// Transform collections
pub fn api_responses_to_users(responses: Vec<ApiUserResponse>) -> Vec<User> {
    responses.into_iter().map(api_response_to_user).collect()
}
```

### Complete Example

```rust
use serde::{Deserialize, Serialize};

// === API Layer (Deserialize) ===
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiTask {
    pub task_id: String,
    pub task_name: String,
    pub assigned_to: Option<String>,
    pub status_code: i32,
    pub created_timestamp: String,
}

// === Domain Layer (Serialize) ===
#[derive(Serialize)]
pub struct Task {
    pub id: String,
    pub name: String,
    
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    
    pub status: TaskStatus,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    Pending,
    InProgress,
    Complete,
    Failed,
}

// === Transformation (Pure Functions) ===
fn status_from_code(code: i32) -> TaskStatus {
    match code {
        0 => TaskStatus::Pending,
        1 => TaskStatus::InProgress,
        2 => TaskStatus::Complete,
        _ => TaskStatus::Failed,
    }
}

pub fn api_task_to_task(api: ApiTask) -> Task {
    Task {
        id: api.task_id,
        name: api.task_name,
        assignee: api.assigned_to,
        status: status_from_code(api.status_code),
    }
}
```

## Local Deserialize Structs

Define structs inline when parsing specific JSON structures that don't need reuse:

```rust
use serde::Deserialize;

pub fn extract_version_from_response(json: &str) -> Result<String, serde_json::Error> {
    // Local struct - only used here
    #[derive(Deserialize)]
    struct VersionResponse {
        version: String,
    }
    
    let response: VersionResponse = serde_json::from_str(json)?;
    Ok(response.version)
}

pub fn parse_paginated_ids(json: &str) -> Result<Vec<String>, serde_json::Error> {
    // Local structs for nested structure
    #[derive(Deserialize)]
    struct Item {
        id: String,
    }
    
    #[derive(Deserialize)]
    struct PaginatedResponse {
        items: Vec<Item>,
        #[allow(dead_code)]
        next_page: Option<String>,
    }
    
    let response: PaginatedResponse = serde_json::from_str(json)?;
    Ok(response.items.into_iter().map(|i| i.id).collect())
}
```

### When to Use Local Structs

- One-time parsing of specific API endpoints
- Extracting subset of fields from large responses
- Intermediate parsing before transformation
- Test fixtures and mocks
