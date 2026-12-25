use super::path::zoom_path;
use super::query::Scope;
use super::stats::{is_folded, node_stats, tree_stats, NodeStats};
use ralph_core::chat_memory::{Entry, EntryView, NodeView, Page, Tree, ZoomChild, ZoomView};
use ralph_server::chat::memory::ThreadInfo;
use serde_json::{json, Value};
use std::path::Path;

fn root_node_json(view: &NodeView, entries: &[Entry], tree: &Tree) -> Value {
    let mut value = node_json(view, tree);
    if let Some(entry) = view.is_leaf.then(|| entries.get(view.node.lo)).flatten() {
        value["entry"] = entry_json(&EntryView {
            i: view.node.lo,
            role: entry.role,
            at: entry.at.clone(),
            text: entry.text.clone(),
        });
    }
    value
}

fn node_json(view: &NodeView, tree: &Tree) -> Value {
    let stats = node_stats(&view.node, tree);
    let folded = is_folded(&stats);
    let NodeStats {
        depth,
        children,
        blocks,
        summarised,
    } = stats;
    json!({
        "id": view.node.id(),
        "lo": view.node.lo,
        "hi": view.node.hi,
        "leaf": view.is_leaf,
        "summary": view.summary,
        "folded": folded,
        "stats": {
            "depth": depth,
            "children": children,
            "blocks": blocks,
            "summarised": summarised,
        },
    })
}

fn entry_json(view: &EntryView) -> Value {
    json!({
        "i": view.i,
        "role": view.role,
        "at": view.at,
        "text": view.text,
    })
}

fn child_json(child: &ZoomChild, tree: &Tree) -> Value {
    match child {
        ZoomChild::Block(view) => {
            let mut value = node_json(view, tree);
            value["kind"] = json!("block");
            value
        }
        ZoomChild::Entry(view) => {
            let mut value = entry_json(view);
            value["kind"] = json!("entry");
            value
        }
    }
}

pub(crate) fn root_body(
    scope: &Scope,
    entries: &[Entry],
    nodes: &[NodeView],
    tree: &Tree,
) -> Value {
    let stats = tree_stats(entries, tree);
    json!({
        "thread": scope.label(),
        "entries": entries.len(),
        "nodes": nodes.iter().map(|view| root_node_json(view, entries, tree)).collect::<Vec<_>>(),
        "stats": {
            "entries": stats.entries,
            "blocks": stats.blocks,
            "summarised": stats.summarised,
            "last_at": stats.last_at,
        },
    })
}

pub(crate) fn zoom_body(scope: &Scope, view: &ZoomView, total: usize, tree: &Tree) -> Value {
    let node = NodeView {
        node: view.node,
        summary: view.summary.clone(),
        is_leaf: view.node.size() == 1,
    };
    json!({
        "thread": scope.label(),
        "node": node_json(&node, tree),
        "path": zoom_path(total, &view.node),
        "children": view.children.iter().map(|child| child_json(child, tree)).collect::<Vec<_>>(),
    })
}

pub(crate) fn entries_body(scope: &Scope, total: usize, page: &Page) -> Value {
    json!({
        "thread": scope.label(),
        "entries": total,
        "items": page.items.iter().map(entry_json).collect::<Vec<_>>(),
        "next_after": page.next_after,
    })
}

pub(crate) fn store_name(store: &Path) -> String {
    store.file_name().map_or_else(
        || "store".to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

pub(crate) fn threads_body(store: &str, threads: &[ThreadInfo]) -> Value {
    json!({
        "store": store,
        "threads": threads
            .iter()
            .map(|thread| json!({
                "name": thread.name,
                "label": thread.label,
                "parked": thread.parked,
                "merged": thread.merged,
            }))
            .collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::golden::assert_golden_in;
    use ralph_core::chat_memory::{root_view, zoom_view, Entry, Node, Role, Tree};

    fn entry(role: Role, minute: usize, text: &str) -> Entry {
        Entry {
            role,
            at: format!("2026-03-01T09:{minute:02}:00Z"),
            text: text.to_string(),
            corrupt: false,
        }
    }

    #[test]
    fn root_empty_chat() {
        let tree = Tree::new();
        let body = root_body(&Scope::Main, &[], &root_view(0, &tree), &tree);
        assert_eq!(
            body,
            serde_json::json!({
                "thread": "main",
                "entries": 0,
                "nodes": [],
                "stats": {
                    "entries": 0,
                    "blocks": 0,
                    "summarised": 0,
                    "last_at": null,
                },
            })
        );
    }

    fn forty_five_entries() -> Vec<Entry> {
        (0..45)
            .map(|i| entry(Role::User, i % 60, &format!("entry {i}")))
            .collect()
    }

    #[test]
    fn a_leaf_root_node_carries_its_entry() {
        let (entries, tree) = (forty_five_entries(), Tree::new());
        let body = root_body(&Scope::Main, &entries, &root_view(45, &tree), &tree);
        let last = body["nodes"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(last["leaf"], true);
        assert_eq!(last["entry"]["i"], 44);
        assert_eq!(last["entry"]["role"], "user");
        assert_eq!(last["entry"]["text"], "entry 44");
        assert_eq!(last["entry"]["at"], "2026-03-01T09:44:00Z");
    }

    #[test]
    fn zoom_body_carries_the_path() {
        let (entries, tree) = (forty_five_entries(), Tree::new());
        let view = zoom_view(&entries, &tree, Node::new(0, 2).unwrap()).unwrap();
        let body = zoom_body(&Scope::Main, &view, 45, &tree);
        assert_eq!(
            body["path"],
            serde_json::json!(["0-31", "0-15", "0-7", "0-3", "0-1"])
        );
    }

    #[test]
    fn threads_golden() {
        let threads = vec![
            ThreadInfo {
                name: "t10".to_string(),
                label: ralph_core::chat_thread::ThreadLabel::parse("epic-4").unwrap(),
                parked: false,
                merged: false,
            },
            ThreadInfo {
                name: "legacy".to_string(),
                label: ralph_core::chat_thread::ThreadLabel::parse("legacy").unwrap(),
                parked: true,
                merged: false,
            },
            ThreadInfo {
                name: "t2".to_string(),
                label: ralph_core::chat_thread::ThreadLabel::parse("spike").unwrap(),
                parked: false,
                merged: true,
            },
        ];
        assert_golden_in(
            "memory",
            "json",
            "threads",
            &serde_json::to_string_pretty(&threads_body("store", &threads)).unwrap(),
        );
    }

    #[test]
    fn store_name_falls_back_without_a_final_component() {
        assert_eq!(store_name(Path::new("/")), "store");
        assert_eq!(store_name(Path::new("")), "store");
        assert_eq!(store_name(Path::new("..")), "store");
    }
}
