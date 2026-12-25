use super::*;

#[test]
fn inline_code_in_a_memory_list_item_stays_in_text_flow() {
    let markdown = concat!(
        "- 2038: A 31/33 (32), B 28/27 (27.5)\n",
        "Reviewer notes: B added `///` doc comments in 2037 and 2038. ",
        "B's 2038 build has no serve_proto frame-size cut.",
    );
    let html = crate::render::render_markdown(markdown);
    assert!(html.contains("<r-prose><ul><li>2038:"));
    assert!(html.contains(r#"B added <code translate="no">///</code> doc comments"#));
    assert!(
        rule_body(&css(), "r-tree li").is_none_or(|body| !body.contains("display: grid;")),
        "the tree row grid applies to Markdown list items"
    );
    assert!(
        rule_body(&css(), "r-tree ul").is_none_or(|body| {
            !body.contains("list-style: none;") && !body.contains("padding: 0;")
        }),
        "the tree list reset removes Markdown bullets and indentation"
    );
}

#[test]
fn tree_cells_stay_in_their_column_and_the_group_spans_the_row() {
    let css = css();
    let cells = [
        ("r-tree li > button,\nr-tree .label", "1"),
        ("r-tree .n", "2"),
        ("r-tree .extent", "3"),
        ("r-tree .sum", "4"),
    ];
    for (selector, column) in cells {
        assert_declares(&css, selector, &format!("grid-column: {column};"));
        assert_declares(&css, selector, "grid-row: 1;");
    }
    let group = "r-tree ul[role=\"group\"]";
    assert_declares(&css, group, "grid-column: 1 / -1;");
    assert_declares(&css, group, "grid-row: 2;");
    assert!(!rule_body(&css, group).unwrap().contains("border"));
}

#[test]
fn the_tree_chevron_is_a_role_token_stroke_that_turns_when_open() {
    let css = css();
    let chevron = "r-tree .chev";
    assert_declares(&css, chevron, "width: 8px;");
    assert_declares(&css, chevron, "height: 8px;");
    assert_declares(&css, chevron, "stroke: var(--r-muted);");
    let open = "r-tree li[aria-expanded=\"true\"] > button .chev";
    assert_declares(&css, open, "transform: rotate(90deg);");
    assert_declares(&css, open, "stroke: var(--r-ink-strong);");
}

#[test]
fn tree_guides_and_the_extent_bar_use_role_tokens() {
    let css = css();
    assert_declares(&css, "r-tree .g", "width: 2ch;");
    assert_declares(
        &css,
        "r-tree .g::before",
        "border-inline-start: 1px solid var(--r-line-strong);",
    );
    assert_declares(&css, "r-tree .extent", "height: 6px;");
    assert_declares(&css, "r-tree .extent .track", "fill: var(--r-line);");
    assert_declares(&css, "r-tree .extent .span", "fill: var(--r-muted);");
}
