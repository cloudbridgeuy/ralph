use super::*;

fn config_block(js: &str) -> &str {
    let start = js.find("function drawConfig").unwrap();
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
