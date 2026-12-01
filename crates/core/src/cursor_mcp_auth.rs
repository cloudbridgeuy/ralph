use serde_json::{Map, Value};
use std::collections::HashSet;

pub struct AuthSource<'a> {
    pub text: &'a str,
    pub fresher_than_target: bool,
}

fn parse_object(text: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str::<Value>(text).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

fn entry_tokens(entry: &Value) -> Option<&Value> {
    let tokens = entry.get("tokens")?;
    let access = tokens.get("access_token")?.as_str()?;
    (!access.is_empty()).then_some(tokens)
}

fn merge_entry(target_entry: Option<&Value>, source_entry: &Value, fresher: bool) -> Option<Value> {
    let source_tokens = entry_tokens(source_entry)?;
    let mut merged = target_entry
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let has_target_tokens = target_entry.and_then(entry_tokens).is_some();
    let should_update =
        !has_target_tokens || (fresher && merged.get("tokens") != Some(source_tokens));
    if !should_update {
        return None;
    }
    merged.insert("tokens".to_string(), source_tokens.clone());
    if let Some(client_info) = source_entry.get("clientInfo").filter(|v| v.is_object()) {
        if fresher || !merged.contains_key("clientInfo") {
            merged.insert("clientInfo".to_string(), client_info.clone());
        }
    }
    let next = Value::Object(merged);
    (target_entry != Some(&next)).then_some(next)
}

/// Merge authenticated MCP server entries from `sources` (ordered newest first)
/// into `target`. Returns `Some(pretty_json)` only when `target` changes.
pub fn merge_mcp_auth(target: Option<&str>, sources: &[AuthSource<'_>]) -> Option<String> {
    let mut root = target.and_then(parse_object).unwrap_or_default();
    let mut seen = HashSet::new();
    let mut changed = false;

    for source in sources {
        let Some(source_map) = parse_object(source.text) else {
            continue;
        };
        for (key, source_entry) in source_map {
            if entry_tokens(&source_entry).is_none() || !seen.insert(key.clone()) {
                continue;
            }
            if let Some(next) =
                merge_entry(root.get(&key), &source_entry, source.fresher_than_target)
            {
                root.insert(key, next);
                changed = true;
            }
        }
    }

    if !changed {
        return None;
    }
    serde_json::to_string_pretty(&Value::Object(root)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn auth_json(value: Value) -> String {
        value.to_string()
    }

    #[test]
    fn seeds_empty_target_with_authenticated_entries_only() {
        let source = auth_json(json!({
            "slack": {
                "tokens": { "access_token": "tok-1", "refresh_token": "ref-1" },
                "scopeStepUp": { "stepUpScopes": [] }
            },
            "unauthed": {
                "clientInfo": { "client_id": "abc" },
                "scopeStepUp": { "stepUpScopes": [] }
            }
        }));

        let merged = merge_mcp_auth(
            None,
            &[AuthSource {
                text: &source,
                fresher_than_target: true,
            }],
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(parsed["slack"]["tokens"]["access_token"], "tok-1");
        assert!(parsed["slack"].get("scopeStepUp").is_none());
        assert!(parsed.get("unauthed").is_none());
    }

    #[test]
    fn fills_missing_tokens_into_existing_scope_step_up_entry() {
        let target = auth_json(json!({
            "slack": {
                "scopeStepUp": { "requestedScopes": ["channels:read"] }
            }
        }));
        let source = auth_json(json!({
            "slack": {
                "tokens": { "access_token": "tok-1" }
            }
        }));

        let merged = merge_mcp_auth(
            Some(&target),
            &[AuthSource {
                text: &source,
                fresher_than_target: false,
            }],
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(parsed["slack"]["tokens"]["access_token"], "tok-1");
        assert_eq!(
            parsed["slack"]["scopeStepUp"]["requestedScopes"],
            json!(["channels:read"])
        );
    }

    #[test]
    fn keeps_target_tokens_when_source_is_older() {
        let target = auth_json(json!({
            "slack": { "tokens": { "access_token": "fresh" } }
        }));
        let source = auth_json(json!({
            "slack": { "tokens": { "access_token": "stale" } }
        }));

        let merged = merge_mcp_auth(
            Some(&target),
            &[AuthSource {
                text: &source,
                fresher_than_target: false,
            }],
        );
        assert!(merged.is_none());
    }

    #[test]
    fn updates_target_tokens_when_source_is_fresher_and_first_source_wins() {
        let target = auth_json(json!({
            "slack": { "tokens": { "access_token": "old" } },
            "local": { "tokens": { "access_token": "keep" } }
        }));
        let newest = auth_json(json!({
            "slack": {
                "tokens": { "access_token": "newest", "refresh_token": "r-new" },
                "clientInfo": { "client_id": "cid-new" }
            }
        }));
        let middle = auth_json(json!({
            "slack": { "tokens": { "access_token": "middle" } }
        }));

        let merged = merge_mcp_auth(
            Some(&target),
            &[
                AuthSource {
                    text: &newest,
                    fresher_than_target: true,
                },
                AuthSource {
                    text: &middle,
                    fresher_than_target: true,
                },
            ],
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(parsed["slack"]["tokens"]["access_token"], "newest");
        assert_eq!(parsed["slack"]["clientInfo"]["client_id"], "cid-new");
        assert_eq!(parsed["local"]["tokens"]["access_token"], "keep");
    }

    #[test]
    fn newest_matching_source_blocks_older_different_source() {
        let target = auth_json(json!({
            "slack": { "tokens": { "access_token": "current" } }
        }));
        let newest = auth_json(json!({
            "slack": { "tokens": { "access_token": "current" } }
        }));
        let older = auth_json(json!({
            "slack": { "tokens": { "access_token": "older" } }
        }));

        let merged = merge_mcp_auth(
            Some(&target),
            &[
                AuthSource {
                    text: &newest,
                    fresher_than_target: true,
                },
                AuthSource {
                    text: &older,
                    fresher_than_target: true,
                },
            ],
        );
        assert!(merged.is_none());
    }

    #[test]
    fn skips_invalid_json_and_empty_tokens() {
        let empty = auth_json(json!({
            "slack": { "tokens": { "access_token": "" } }
        }));
        let valid = auth_json(json!({
            "slack": { "tokens": { "access_token": "valid" } }
        }));

        let merged = merge_mcp_auth(
            Some("{broken"),
            &[
                AuthSource {
                    text: "{not json",
                    fresher_than_target: true,
                },
                AuthSource {
                    text: &empty,
                    fresher_than_target: true,
                },
                AuthSource {
                    text: &valid,
                    fresher_than_target: true,
                },
            ],
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(parsed["slack"]["tokens"]["access_token"], "valid");
    }
}
