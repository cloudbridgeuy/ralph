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
fn a_source_is_a_src_cell_not_a_pill() {
    let js = script();
    let block = config_block(&js);
    assert!(block.contains("class: row.source === \"default\" ? \"src\" : \"src own\""));
    assert!(!block.contains("const tone"));
    assert!(!block.contains("\"info\""));
}

#[test]
fn a_redacted_value_keeps_its_outline_neutral_hidden_pill() {
    let js = script();
    let block = config_block(&js);
    assert!(block.contains("variant: \"outline\""));
    assert!(block.contains("tone: \"neutral\""));
}

#[test]
fn the_default_source_is_muted_and_the_rest_ink() {
    let css = css();
    assert_declares(&css, "r-kv dd.src", "color: var(--r-muted);");
    assert_declares(&css, "r-kv dd.src", "font-size: 12px;");
    assert_declares(&css, "r-kv dd.src", "text-align: right;");
    assert_declares(&css, "r-kv dd.src.own", "color: var(--r-ink);");
}

#[test]
fn the_precedence_list_is_one_constant_in_override_order() {
    assert!(
        script().contains("const CONFIG_SOURCES = [\"default\", \"global\", \"store\", \"env\"];")
    );
}

#[test]
fn the_stat_line_is_built_by_a_pure_counting_function() {
    let js = script();
    let start = js.find("function configStatLine(rows)").unwrap();
    let body = &js[start..];
    let body = &body[..body.find("\n}\n").unwrap()];
    assert!(body.contains("rows.length + \" settings\""));
    assert!(body.contains("CONFIG_SOURCES.map("));
    assert!(body.contains("row.source === source"));
    assert!(body.contains("\"hidden \" + rows.filter((row) => row.redacted).length"));
    assert!(body.contains(".join(\" \\u00b7 \")"));
    assert!(!body.contains("document"));
}

#[test]
fn the_screen_opens_with_a_config_crumb_the_precedence_and_the_stat_line() {
    let js = script();
    for needle in [
        "crumbs([{ label: \"config\", hash: null }])",
        "CONFIG_SOURCES.join(\" < \")",
        "class: \"precedence\"",
        "class: \"config-head\"",
    ] {
        assert!(js.contains(needle), "{needle}");
    }
    let block = config_block(&js);
    assert!(block.contains("configHead()"));
    assert!(block.contains("configStatLine(data.rows)"));
    assert!(block.contains("class: \"statline\""));
}

#[test]
fn the_precedence_sits_at_the_right_in_12px_muted() {
    let css = css();
    assert_declares(&css, ".config-head", "display: flex;");
    assert_declares(&css, ".config-head", "justify-content: space-between;");
    assert_declares(&css, ".config-head .precedence", "color: var(--r-muted);");
    assert_declares(&css, ".config-head .precedence", "font-size: 12px;");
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
fn a_long_value_wraps_after_commas_and_never_inside_a_token() {
    let js = script();
    let start = js.find("function commaChunks(text)").unwrap();
    let body = &js[start..];
    let body = &body[..body.find("\n}\n").unwrap()];
    assert!(body.contains(".split(\",\")"));
    assert!(!body.contains("document"));
    assert!(js.contains("el(\"wbr\")"));
    assert!(config_block(&js).contains("configValue(row.value)"));
    let css = css();
    assert_declares(
        &css,
        ".config-grid r-kv dt,\n.config-grid r-kv dd",
        "overflow-wrap: break-word;",
    );
    assert!(!css.contains("\n.config-grid r-kv dt {"));
}

#[test]
fn the_empty_state_says_no_settings_and_offers_the_show_chip() {
    let js = script();
    let block = config_block(&js);
    assert!(block.contains("emptyState(\"No settings.\")"));
    assert!(block.contains("\"ralph config show\""));
    assert!(block.contains("class: \"cmd\""));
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
