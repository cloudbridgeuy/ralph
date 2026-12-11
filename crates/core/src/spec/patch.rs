use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Map, Value};

use super::{SpecError, SpecLimits};

#[derive(Debug, Deserialize)]
pub(super) struct RawSpec {
    pub root: String,
    pub elements: BTreeMap<String, RawElement>,
    #[serde(default = "empty_obj")]
    pub state: Value,
}

#[derive(Debug, Deserialize)]
pub(super) struct RawElement {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default = "empty_obj")]
    pub props: Value,
    #[serde(default)]
    pub children: Vec<String>,
    #[serde(default)]
    pub visible: Option<Value>,
    #[serde(default)]
    pub repeat: Option<RepeatSpec>,
}

#[derive(Debug, Deserialize)]
pub(super) struct RepeatSpec {
    #[serde(rename = "statePath", alias = "path")]
    pub state_path: String,
}

#[derive(Debug, Deserialize)]
struct PatchOp {
    op: String,
    path: String,
    #[serde(default)]
    value: Option<Value>,
}

fn empty_obj() -> Value {
    Value::Object(Map::new())
}

fn bad_patch(msg: impl Into<String>) -> SpecError {
    SpecError::InvalidPatch(msg.into())
}

pub(super) fn parse_raw(input: &str, limits: &SpecLimits) -> Result<RawSpec, SpecError> {
    if input.len() > limits.max_bytes {
        return Err(SpecError::InputTooLarge);
    }
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(SpecError::InvalidJson("empty spec".into()));
    }
    let doc = match serde_json::from_str::<Value>(trimmed) {
        Ok(Value::Object(m)) if m.contains_key("root") && !m.contains_key("op") => Value::Object(m),
        _ => apply_jsonl(trimmed)?,
    };
    let raw: RawSpec =
        serde_json::from_value(doc).map_err(|e| SpecError::InvalidJson(e.to_string()))?;
    if raw.elements.len() > limits.max_elements {
        return Err(SpecError::LimitExceeded("max_elements"));
    }
    Ok(raw)
}

fn apply_jsonl(input: &str) -> Result<Value, SpecError> {
    let mut doc = empty_obj();
    for line in input.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let patch: PatchOp =
            serde_json::from_str(line).map_err(|e| SpecError::InvalidJson(e.to_string()))?;
        apply_op(&mut doc, patch)?;
    }
    Ok(doc)
}

fn parse_index(key: &str) -> Result<usize, SpecError> {
    key.parse()
        .map_err(|_| bad_patch(format!("bad index: {key}")))
}

fn apply_op(doc: &mut Value, patch: PatchOp) -> Result<(), SpecError> {
    let rest = patch
        .path
        .strip_prefix('/')
        .ok_or_else(|| bad_patch(format!("invalid pointer: {}", patch.path)))?;
    let tokens: Vec<String> = rest
        .split('/')
        .map(|p| p.replace("~1", "/").replace("~0", "~"))
        .collect();
    let (last, parents) = tokens.split_last().ok_or_else(|| bad_patch("empty path"))?;
    let mut target = doc;
    for key in parents {
        target = match target {
            Value::Object(map) => map.entry(key.clone()).or_insert_with(empty_obj),
            Value::Array(arr) => {
                let idx = parse_index(key)?;
                arr.get_mut(idx)
                    .ok_or_else(|| bad_patch("index out of bounds"))?
            }
            _ => return Err(bad_patch("parent is not container")),
        };
    }
    match patch.op.as_str() {
        "add" | "replace" => {
            let value = patch.value.ok_or_else(|| bad_patch("missing value"))?;
            set_slot(target, last, value, patch.op == "replace")
        }
        "remove" => remove_slot(target, last),
        other => Err(bad_patch(format!("unsupported op: {other}"))),
    }
}

fn set_slot(target: &mut Value, key: &str, value: Value, replace: bool) -> Result<(), SpecError> {
    match target {
        Value::Object(map) => {
            if replace && !map.contains_key(key) {
                return Err(bad_patch(format!("missing key: {key}")));
            }
            map.insert(key.to_string(), value);
            Ok(())
        }
        Value::Array(arr) if key == "-" && !replace => {
            arr.push(value);
            Ok(())
        }
        Value::Array(arr) => {
            let idx = parse_index(key)?;
            if replace {
                *arr.get_mut(idx)
                    .ok_or_else(|| bad_patch("replace out of bounds"))? = value;
            } else if idx <= arr.len() {
                arr.insert(idx, value);
            } else {
                return Err(bad_patch("add out of bounds"));
            }
            Ok(())
        }
        _ => Err(bad_patch("target is not container")),
    }
}

fn remove_slot(target: &mut Value, key: &str) -> Result<(), SpecError> {
    match target {
        Value::Object(map) => map
            .remove(key)
            .map(|_| ())
            .ok_or_else(|| bad_patch(format!("missing key: {key}"))),
        Value::Array(arr) => {
            let idx = parse_index(key)?;
            (idx < arr.len())
                .then(|| arr.remove(idx))
                .map(|_| ())
                .ok_or_else(|| bad_patch("remove out of bounds"))
        }
        _ => Err(bad_patch("target is not container")),
    }
}
