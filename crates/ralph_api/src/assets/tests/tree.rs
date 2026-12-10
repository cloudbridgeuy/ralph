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
}

#[test]
fn memory_lists_keep_square_bullets_and_indentation() {
    let html = crate::render::render_markdown("- first\n- second");
    assert!(html.contains("<r-prose><ul><li>first</li><li>second</li></ul>"));
    let css = css();
    assert_declares(&css, "r-prose ul", "list-style: square;");
    assert_declares(&css, "r-prose ul,\nr-prose ol", "padding-left: 3ch;");
    assert!(
        rule_body(&css, "r-tree ul").is_none_or(|body| {
            !body.contains("list-style: none;") && !body.contains("padding: 0;")
        }),
        "the tree list reset removes Markdown bullets and indentation"
    );
}

#[test]
fn tree_rows_are_a_four_column_grid() {
    let css = css();
    let row = "r-tree li[role=\"treeitem\"]";
    assert_declares(&css, row, "display: grid;");
    assert_declares(
        &css,
        row,
        "grid-template-columns: minmax(24ch, 2fr) 7ch 9ch minmax(0, 1fr);",
    );
    assert_declares(&css, row, "column-gap: 1.5ch;");
    assert_declares(&css, "r-tree li[role=\"none\"]", "display: block;");
}

#[test]
fn structural_tree_lists_have_no_markers_or_indentation() {
    let css = css();
    let lists = "r-tree ul[role=\"group\"],\nr-tree ul[role=\"tree\"]";
    for declaration in ["margin: 0;", "padding: 0;", "list-style: none;"] {
        assert_declares(&css, lists, declaration);
    }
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
fn the_tree_summary_clips_on_one_line_and_the_count_aligns_right() {
    let css = css();
    for declaration in [
        "white-space: nowrap;",
        "overflow: hidden;",
        "text-overflow: ellipsis;",
        "color: var(--r-muted);",
    ] {
        assert_declares(&css, "r-tree .sum", declaration);
    }
    assert_declares(&css, "r-tree .n", "text-align: right;");
    assert_declares(&css, "r-tree .n", "font-variant-numeric: tabular-nums;");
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

#[test]
fn the_old_tree_text_markers_are_gone() {
    let css = css();
    assert!(!css.contains("r-tree .meta"));
    assert!(!css.contains("content: \"- \""));
    assert!(!css.contains("content: \"+ \""));
}
