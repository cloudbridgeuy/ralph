use super::*;
use std::collections::BTreeSet;

const APP_CSS_CLASSES: [&str; 22] = [
    "g",
    "chev",
    "id",
    "n",
    "extent",
    "track",
    "span",
    "sum",
    "stackable",
    "num",
    "clip",
    "state",
    "aside",
    "title",
    "what",
    "why",
    "next",
    "btn",
    "icon",
    "config-head",
    "precedence",
    "config-grid",
];

fn memory_css() -> String {
    format!("\n{}", include_str!("../../../assets/css/memory.css"))
}

fn threads_css() -> String {
    format!("\n{}", include_str!("../../../assets/css/threads.css"))
}

fn script_classes(js: &str) -> BTreeSet<String> {
    js.split("class: \"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .flat_map(|names| names.split(' ').map(str::to_string))
        .collect()
}

fn selector_classes(css: &str) -> BTreeSet<String> {
    css.lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('@') && (line.ends_with('{') || line.ends_with(',')))
        .flat_map(|line| {
            line.split('.').skip(1).map(|rest| {
                rest.chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .collect::<String>()
            })
        })
        .filter(|name| !name.is_empty())
        .collect()
}

#[test]
fn memory_css_is_in_the_app_sheet_before_threads_css_which_is_last() {
    assert!(find("/assets/memory.css").is_none());
    assert!(find("/assets/threads.css").is_none());
    assert!(!shell().contains("memory.css"));
    assert!(!shell().contains("threads.css"));
    let app = css();
    let memory = memory_css();
    let threads = threads_css();
    let at = app.find(memory.trim_start()).unwrap();
    assert!(at > app.find("r-tree button:focus-visible").unwrap());
    assert!(app.find(threads.trim_start()).unwrap() > at);
    assert!(app.ends_with(threads.trim_start()));
}

#[test]
fn css_files_stay_under_1000_lines() {
    for (name, text) in [
        ("css/base.css", include_str!("../../../assets/css/base.css")),
        (
            "css/table.css",
            include_str!("../../../assets/css/table.css"),
        ),
        ("css/data.css", include_str!("../../../assets/css/data.css")),
        (
            "css/states.css",
            include_str!("../../../assets/css/states.css"),
        ),
        (
            "css/controls.css",
            include_str!("../../../assets/css/controls.css"),
        ),
        ("css/code.css", include_str!("../../../assets/css/code.css")),
        ("css/tree.css", include_str!("../../../assets/css/tree.css")),
        (
            "css/responsive.css",
            include_str!("../../../assets/css/responsive.css"),
        ),
        (
            "css/memory.css",
            include_str!("../../../assets/css/memory.css"),
        ),
        (
            "css/threads.css",
            include_str!("../../../assets/css/threads.css"),
        ),
    ] {
        let lines = text.lines().count();
        assert!(lines < 1000, "{name} has {lines} lines");
    }
}

#[test]
fn every_focusable_control_has_a_visible_outline() {
    let css = css();
    for selector in [
        ".thread-rail :focus-visible",
        ".crumbs a:focus-visible",
        "r-tree li > button:focus-visible",
        "r-table tbody tr[tabindex]:focus-visible",
        ".entry-button:focus-visible",
        ".btn:focus-visible",
        "r-code pre:focus-visible",
    ] {
        assert_declares(&css, selector, "outline: 2px solid var(--r-accent);");
    }
    for (selector, offset) in [
        (".thread-rail :focus-visible", "-2px"),
        (".crumbs a:focus-visible", "1px"),
        ("r-tree li > button:focus-visible", "-2px"),
        ("r-table tbody tr[tabindex]:focus-visible", "-2px"),
    ] {
        assert_declares(&css, selector, &format!("outline-offset: {offset};"));
    }
}

#[test]
fn rail_stacks_and_content_split_uses_available_width() {
    let css = memory_css();
    assert_declares(
        &css,
        ".memory-layout",
        "grid-template-columns: 22ch minmax(0, 1fr);",
    );
    assert_declares(&css, ".memory-content", "container: memory / inline-size;");
    assert_declares(&css, ".thread-rail", "overflow-y: auto;");
    let viewport = css.split_once("@media (max-width: 760px) {").unwrap().1;
    assert!(viewport.contains(".memory-layout {\n    grid-template-columns: 1fr;"));
    assert!(viewport.contains(".thread-rail {\n    max-block-size: 30vh;"));
    let container = css
        .split_once("@container memory (max-width: 760px) {")
        .unwrap()
        .1;
    assert!(container.contains(".split {\n    grid-template-columns: 1fr;"));
    assert!(container.contains("border-inline-start: 0;"));
    let current = r#".thread-rail a[aria-current="page"]"#;
    assert_declares(&css, current, "border-inline-start-color: var(--r-accent);");
    assert_declares(&css, current, "color: var(--r-ink-strong);");
    assert!(!css.contains(".tabs"));
}

const ROW_BAR: &str = "box-shadow: inset 2px 0 0 var(--r-accent);";
const ROW_SELECTED: &str = "r-tree li[aria-selected=\"true\"]::before";
const ROW_HOVER: &str = "r-tree li[role=\"treeitem\"]:not([aria-selected=\"true\"]):hover:not(:has(> ul[role=\"group\"]:hover)):not(:has(> button:active))::before";
const ROW_BASE: &str = "r-tree li[role=\"treeitem\"]::before";

#[test]
fn the_selected_tree_row_has_the_selected_fill_and_accent_bar() {
    let css = memory_css();
    assert_declares(&css, ROW_SELECTED, "background: var(--r-selected);");
    assert_declares(&css, ROW_SELECTED, ROW_BAR);
}

#[test]
fn the_row_fill_cannot_cover_the_child_group_or_collapse() {
    let css = memory_css();
    assert_declares(&css, ROW_BASE, "content: \"\";");
    assert_declares(&css, ROW_BASE, "grid-column: 1 / -1;");
    assert_declares(&css, ROW_BASE, "grid-row: 1;");
    assert_declares(&css, ROW_BASE, "align-self: stretch;");
    assert!(rule_body(&css, ROW_HOVER).is_some());
}

#[test]
fn the_selected_selector_matches_the_attribute_the_script_sets_on_the_row() {
    let js = script();
    assert!(ROW_SELECTED.contains("li[aria-selected=\"true\"]"));
    assert!(js.contains("item.setAttribute(\"aria-selected\", \"true\");"));
    assert!(js.contains("function markSelected(list, item)"));
    assert!(js.contains("markSelected(tree, item);"));
    assert!(js.contains("markSelected(list, item);"));
    assert!(js.contains("const item = button.parentElement;"));
    assert!(js.contains("el(\"li\", null, { role: \"treeitem\""));
}

#[test]
fn every_script_class_has_a_rule_and_every_memory_rule_is_used() {
    let app = css();
    for owned in APP_CSS_CLASSES {
        assert!(app.contains(&format!(".{owned}")), "app.css lacks .{owned}");
    }
    let used = script_classes(&script());
    let ruled: BTreeSet<String> = selector_classes(&memory_css())
        .union(&selector_classes(&threads_css()))
        .cloned()
        .collect();
    for name in used
        .iter()
        .filter(|name| !APP_CSS_CLASSES.contains(&name.as_str()))
    {
        assert!(
            ruled.contains(name),
            "css/memory.css and css/threads.css lack a rule for .{name}"
        );
    }
    for name in &ruled {
        assert!(used.contains(name), "the script never sets .{name}");
    }
    assert!(!ruled.is_empty());
}

#[test]
fn the_pager_buttons_take_their_look_from_controls_and_memory_adds_layout_and_disabled() {
    let css = memory_css();
    assert!(!css.contains("\n.btn "));
    assert!(!css.contains("\n.btn:"));
    let controls = format!("\n{}", include_str!("../../../assets/css/controls.css"));
    assert!(controls.contains("\n.btn {\n"));
    assert_declares(&css, ".pager .btn", "display: inline-flex;");
    assert_declares(&css, ".pager .btn", "align-items: center;");
    assert_declares(
        &css,
        ".pager .btn[aria-disabled=\"true\"]",
        "color: var(--r-muted);",
    );
    assert_declares(
        &css,
        ".pager .btn[aria-disabled=\"true\"]",
        "border-color: var(--r-line);",
    );
}

#[test]
fn entry_previews_clip_and_the_message_keeps_code_formatting() {
    let app = css();
    assert!(!app.contains("r-table tr.full"));
    assert_declares(&app, "r-table .clip", "white-space: nowrap;");
    assert_declares(&app, "r-table .clip", "text-overflow: ellipsis;");
    assert!(!app.contains("r-table.stackable td:not(.clip)"));
    assert_declares(&app, "r-code pre", "white-space: pre;");
    assert_declares(&app, "r-code pre", "overflow-wrap: normal;");
}

#[test]
fn message_reader_fits_the_viewport_and_scrolls_only_its_body() {
    let css = memory_css();
    let reader = ".memory-message[open]";
    assert_declares(&css, reader, "inline-size: min(96ch, calc(100% - 2rem));");
    assert_declares(&css, reader, "max-block-size: 90dvh;");
    assert_declares(&css, reader, r#"". . ." 1rem / 1rem minmax(0, 1fr) 1rem;"#);
    assert_declares(&css, ".message-body", "grid-area: message;");
    assert_declares(&css, ".message-body", "overflow: auto;");
    assert_declares(
        &css,
        ".memory-message::backdrop",
        "background: var(--r-bg);",
    );
    assert_declares(&css, "html:has(.memory-message[open])", "overflow: hidden;");
}
