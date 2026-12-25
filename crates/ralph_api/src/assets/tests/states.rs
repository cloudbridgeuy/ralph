use super::*;

fn function_body(js: &str, name: &str) -> String {
    let start = js
        .find(&format!("function {name}("))
        .unwrap_or_else(|| panic!("no function {name}"));
    let rest = &js[start..];
    let end = rest.find("\n}\n").unwrap_or(rest.len());
    rest[..end].to_string()
}

#[test]
fn failure_builds_the_what_why_next_markup_with_a_btn_retry() {
    let body = function_body(&script(), "failure");
    assert!(body.contains(r#"class: "btn""#), "{body}");
    assert!(body.contains(r#"class: "what""#), "{body}");
    assert!(body.contains(r#"class: "why""#), "{body}");
    assert!(body.contains(r#"class: "next""#), "{body}");
    assert!(body.contains(r#"role: "alert""#), "{body}");
}

#[test]
fn failure_sets_the_server_message_as_text_only() {
    let js = script();
    let body = function_body(&js, "failure");
    assert!(body.contains("why.textContent ="), "{body}");
    assert!(!body.contains("innerHTML"), "{body}");
    for line in js.lines().filter(|line| line.contains("why")) {
        assert!(!line.contains("innerHTML"), "{line}");
    }
}

#[test]
fn node_and_text_retries_run_the_same_loader_again() {
    let js = script();
    assert!(function_body(&js, "openNode").contains("openNode(item, ctx, true)"));
    assert!(
        function_body(&js, "fillRendered").contains("fillRendered(row, markdown, true, isCurrent)")
    );
    assert!(function_body(&js, "show").contains("show(true)"));
}

#[test]
fn a_retry_moves_focus_to_a_tabindex_target_or_the_new_retry_button() {
    let js = script();
    assert!(function_body(&js, "focusTarget").contains(r#"setAttribute("tabindex", "-1")"#));
    assert!(function_body(&js, "focusTarget").contains(".focus()"));
    assert!(function_body(&js, "focusRetry").contains(".focus()"));
    for name in ["show", "fillRendered", "selectNode"] {
        assert!(function_body(&js, name).contains("focusTarget("), "{name}");
    }
    for name in ["show", "openNode", "fillRendered", "selectNode"] {
        assert!(function_body(&js, name).contains("focusRetry("), "{name}");
    }
}

#[test]
fn a_successful_retry_focuses_a_treeitem_button_not_a_role_none_or_group() {
    let js = script();
    let open = function_body(&js, "openNode");
    assert!(!open.contains("focusTarget(group)"), "{open}");
    assert!(
        open.contains(r#"group.querySelector(':scope > li[role="treeitem"] > button')"#),
        "{open}"
    );
    assert!(open.contains("parentButton(item)"), "{open}");
    let fill = function_body(&js, "fillRendered");
    assert!(!fill.contains("focusTarget(row)"), "{fill}");
    assert!(fill.contains("row.firstElementChild"), "{fill}");
    assert!(fill.contains("focusTarget(prose)"), "{fill}");
    assert!(!fill.contains("parentButton(row)"), "{fill}");
    let parent = function_body(&js, "parentButton");
    assert!(
        parent.contains(r#"closest('[role="treeitem"]')"#),
        "{parent}"
    );
    assert!(!js.contains(r#"role: "none", tabindex"#));
    assert!(!js.contains(r#"role: "group", tabindex"#));
}
