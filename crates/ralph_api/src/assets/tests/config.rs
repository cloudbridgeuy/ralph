use super::*;

fn config_block(js: &str) -> &str {
    function_block(js, "drawConfig")
}

fn function_block<'a>(js: &'a str, name: &str) -> &'a str {
    let start = js.find(&format!("function {name}(")).unwrap();
    let rest = &js[start..];
    let end = rest[1..]
        .find("\nfunction ")
        .map_or(rest.len(), |at| at + 1);
    &rest[..end]
}

#[test]
fn the_precedence_list_is_one_constant_in_override_order() {
    assert!(
        script().contains("const CONFIG_SOURCES = [\"default\", \"global\", \"store\", \"env\"];")
    );
}

#[test]
fn the_sections_sit_in_a_two_column_grid_that_drops_to_one_at_760px() {
    let css = css();
    assert_declares(&css, ".config-grid", "display: grid;");
    assert_declares(
        &css,
        ".config-grid",
        "grid-template-columns: repeat(2, minmax(0, 1fr));",
    );
    let media = css
        .find("@media (max-width: 760px) {")
        .map(|at| &css[at..])
        .unwrap();
    assert!(media.contains("  .config-grid {\n    grid-template-columns: minmax(0, 1fr);\n  }"));
}

#[test]
fn the_script_wraps_the_boxes_in_the_grid() {
    let js = script();
    let block = config_block(&js);
    assert!(block.contains("class: \"config-grid\""));
    assert!(block.contains("...boxes"));
}

#[test]
fn the_failure_has_a_status_pill_the_title_why_retry_and_the_check_chip() {
    let js = script();
    let block = function_block(&js, "configFailure");
    for needle in [
        "failedPill(String(error.status))",
        "\"Config did not load.\"",
        "error.why",
        "\"Retry\"",
        "\"ralph config check\"",
        "class: \"cmd\"",
    ] {
        assert!(block.contains(needle), "{needle}");
    }
    assert!(!js.contains("Fix config.toml"));
}

#[test]
fn a_non_string_value_still_draws() {
    let js = script();
    let body = function_block(&js, "commaChunks");
    assert!(body.contains("text === null || text === undefined ? \"\" : String(text)"));
    assert!(body.contains(".split(\",\")"));
    assert!(!body.contains("text.split"));
}
