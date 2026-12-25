use super::{assert_declares, css};

#[test]
fn a_clip_cell_cuts_with_an_ellipsis_on_the_real_width() {
    let css = css();
    for declaration in [
        "max-width: 0;",
        "width: 100%;",
        "white-space: nowrap;",
        "overflow: hidden;",
        "text-overflow: ellipsis;",
    ] {
        assert_declares(&css, "r-table .clip", declaration);
    }
}

const SELECTED: &str = "r-table tbody tr[aria-selected=\"true\"] > td";
const BARS: &str = "r-table tbody tr[aria-selected=\"true\"] > td:first-child,\nr-table tbody tr.open > td:first-child";

#[test]
fn a_selected_row_gets_the_selected_fill_and_an_accent_bar() {
    let css = css();
    assert_declares(&css, SELECTED, "background: var(--r-selected);");
    assert_declares(&css, BARS, "border-left-color: var(--r-accent);");
}

fn narrow_block(css: &str) -> &str {
    let start = css.find("@media (max-width: 760px) {").unwrap();
    let rest = &css[start..];
    let end = rest.find("\n}\n").unwrap();
    &rest[..end]
}

#[test]
fn the_stackable_table_stacks_at_760px_or_narrower() {
    let css = css();
    let block = narrow_block(&css);
    for needle in [
        "r-table.stackable thead {\n    display: none;",
        "r-table.stackable tbody tr:not(.state) {\n    display: grid;",
        "r-table.stackable td.clip {\n    grid-column: 1 / -1;",
    ] {
        assert!(block.contains(needle), "{needle}");
    }
}

#[test]
fn only_the_stackable_class_changes_a_table_at_760px() {
    let css = css();
    let block = narrow_block(&css);
    for line in block.lines().filter(|line| line.contains("r-table")) {
        assert!(line.contains("r-table.stackable"), "{line}");
    }
}
