use std::collections::BTreeSet;

use serde_json::{Map, Value};

use super::ast::{ResolvedComponent, ResolvedNode};
use super::patch::{RawElement, RawSpec};
use super::{SpecError, SpecLimits};

#[derive(Clone, Copy)]
struct Scope<'a> {
    state: &'a Value,
    item: Option<&'a Value>,
    index: Option<usize>,
}

struct Resolver<'a> {
    raw: &'a RawSpec,
    limits: &'a SpecLimits,
    visiting: BTreeSet<String>,
    nodes: usize,
}

pub(super) fn resolve_tree(raw: &RawSpec, limits: &SpecLimits) -> Result<ResolvedNode, SpecError> {
    let mut resolver = Resolver {
        raw,
        limits,
        visiting: BTreeSet::new(),
        nodes: 0,
    };
    let scope = Scope {
        state: &raw.state,
        item: None,
        index: None,
    };
    resolver
        .expand(&raw.root, scope, 0)?
        .into_iter()
        .next()
        .ok_or_else(|| SpecError::MissingElement(raw.root.clone()))
}

impl<'a> Resolver<'a> {
    fn expand(
        &mut self,
        id: &str,
        scope: Scope<'a>,
        depth: usize,
    ) -> Result<Vec<ResolvedNode>, SpecError> {
        if depth > self.limits.max_depth {
            return Err(SpecError::LimitExceeded("max_depth"));
        }
        if !self.visiting.insert(id.to_string()) {
            return Err(SpecError::CycleDetected(id.to_string()));
        }
        let result = self.expand_inner(id, scope, depth);
        self.visiting.remove(id);
        result
    }

    fn expand_inner(
        &mut self,
        id: &str,
        scope: Scope<'a>,
        depth: usize,
    ) -> Result<Vec<ResolvedNode>, SpecError> {
        let elem = self
            .raw
            .elements
            .get(id)
            .ok_or_else(|| SpecError::MissingElement(id.to_string()))?;
        let Some(repeat) = &elem.repeat else {
            return Ok(self.build_one(elem, scope, depth)?.into_iter().collect());
        };
        let items = lookup(scope.state, &repeat.state_path)
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        if items.len() > self.limits.max_repeat {
            return Err(SpecError::LimitExceeded("max_repeat"));
        }
        let mut out = Vec::with_capacity(items.len());
        for (idx, item) in items.iter().enumerate() {
            let child_scope = Scope {
                state: scope.state,
                item: Some(item),
                index: Some(idx),
            };
            out.extend(self.build_one(elem, child_scope, depth)?);
        }
        Ok(out)
    }

    fn build_one(
        &mut self,
        elem: &RawElement,
        scope: Scope<'a>,
        depth: usize,
    ) -> Result<Option<ResolvedNode>, SpecError> {
        if elem.visible.as_ref().is_some_and(|v| !is_visible(v, scope)) {
            return Ok(None);
        }
        self.nodes += 1;
        if self.nodes > self.limits.max_nodes {
            return Err(SpecError::LimitExceeded("max_nodes"));
        }
        let tagged =
            serde_json::json!({ "type": &elem.kind, "props": resolve_value(&elem.props, scope) });
        let component = serde_json::from_value::<ResolvedComponent>(tagged)
            .map_err(|e| SpecError::InvalidComponent(e.to_string()))?;
        let mut children = Vec::new();
        for child_id in &elem.children {
            children.extend(self.expand(child_id, scope, depth + 1)?);
        }
        Ok(Some(ResolvedNode {
            component,
            children,
        }))
    }
}

fn lookup<'a>(root: &'a Value, ptr: &str) -> Option<&'a Value> {
    if ptr.is_empty() || ptr == "/" {
        Some(root)
    } else {
        root.pointer(ptr)
    }
}

fn resolve_value(value: &Value, scope: Scope<'_>) -> Value {
    match value {
        Value::Object(map) => resolve_object(map, scope),
        Value::Array(arr) => Value::Array(arr.iter().map(|v| resolve_value(v, scope)).collect()),
        other => other.clone(),
    }
}

fn resolve_object(map: &Map<String, Value>, scope: Scope<'_>) -> Value {
    if map.len() == 1 {
        if let Some(ptr) = map.get("$state").and_then(Value::as_str) {
            return lookup(scope.state, ptr).cloned().unwrap_or(Value::Null);
        }
        if let Some(ptr) = map.get("$item").and_then(Value::as_str) {
            return scope
                .item
                .and_then(|v| lookup(v, ptr))
                .cloned()
                .unwrap_or(Value::Null);
        }
        if map.contains_key("$index") {
            return Value::from(scope.index.unwrap_or(0));
        }
        if let Some(tpl) = map.get("$template").and_then(Value::as_str) {
            return Value::String(interpolate(tpl, scope));
        }
    }
    let resolved = map
        .iter()
        .map(|(k, v)| (k.clone(), resolve_value(v, scope)))
        .collect();
    Value::Object(resolved)
}

fn interpolate(tpl: &str, scope: Scope<'_>) -> String {
    let (mut out, mut rest) = (String::with_capacity(tpl.len()), tpl);
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let expr = &after[..end];
        let val = match expr {
            "$index" => scope.index.unwrap_or(0).to_string(),
            "$item" => scope.item.map(value_text).unwrap_or_default(),
            _ => expr
                .strip_prefix("$item")
                .map_or_else(
                    || lookup(scope.state, expr),
                    |ptr| scope.item.and_then(|v| lookup(v, ptr)),
                )
                .map(value_text)
                .unwrap_or_default(),
        };
        out.push_str(&val);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn value_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|v| v != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn is_visible(cond: &Value, scope: Scope<'_>) -> bool {
    let Value::Object(map) = cond else {
        return truthy(cond);
    };
    if let Some(arr) = map.get("$and").and_then(Value::as_array) {
        arr.iter().all(|c| is_visible(c, scope))
    } else if let Some(arr) = map.get("$or").and_then(Value::as_array) {
        arr.iter().any(|c| is_visible(c, scope))
    } else if let Some(sub) = map.get("not") {
        !is_visible(sub, scope)
    } else if let Some([a, b]) = map.get("eq").and_then(Value::as_array).map(Vec::as_slice) {
        resolve_value(a, scope) == resolve_value(b, scope)
    } else if let Some([a, b]) = map.get("neq").and_then(Value::as_array).map(Vec::as_slice) {
        resolve_value(a, scope) != resolve_value(b, scope)
    } else if map.contains_key("$state") || map.contains_key("$item") {
        truthy(&resolve_object(map, scope))
    } else {
        false
    }
}
