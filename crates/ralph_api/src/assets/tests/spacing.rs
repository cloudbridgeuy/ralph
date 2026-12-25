use super::*;

fn spacing_declarations(css: &str) -> Vec<&str> {
    let mut all = declarations(css, "margin");
    all.extend(declarations(css, "padding"));
    all
}

#[test]
fn spacing_declarations_collect_margins_and_paddings() {
    let css = "a {\n  margin: 0;\n  padding-left: 1ch;\n  color: red;\n}\n";
    assert_eq!(
        spacing_declarations(css),
        vec!["margin: 0;", "padding-left: 1ch;"]
    );
}

#[test]
fn spacing_has_no_rem() {
    let css = css();
    let spacing = spacing_declarations(&css);
    assert!(!spacing.is_empty());
    for line in spacing {
        assert!(!line.contains("rem"), "{line}");
    }
}

const SPACING_GRID: [&str; 4] = ["0", "10px", "20px", "30px"];
const FINE_PADDING_SELECTORS: [&str; 2] = ["r-table th,\nr-table td", "r-prose th,\nr-prose td"];

fn vertical_tokens(line: &str) -> Vec<&str> {
    let Some((property, value)) = line.trim_end_matches(';').split_once(": ") else {
        return Vec::new();
    };
    let values: Vec<&str> = value.split(' ').collect();
    match property {
        "margin" | "padding" => match values.len() {
            1 | 2 => vec![values[0]],
            _ => vec![values[0], values[2]],
        },
        "margin-top"
        | "margin-bottom"
        | "margin-block"
        | "margin-block-start"
        | "margin-block-end"
        | "padding-top"
        | "padding-bottom"
        | "padding-block"
        | "padding-block-start"
        | "padding-block-end" => values,
        _ => Vec::new(),
    }
}

fn vertical_violations(css: &str) -> Vec<String> {
    let mut found = Vec::new();
    for chunk in css.split('}') {
        let Some((head, body)) = chunk.rsplit_once('{') else {
            continue;
        };
        let selector = head.trim();
        for line in body.lines().map(str::trim) {
            let fine = line.starts_with("padding") && FINE_PADDING_SELECTORS.contains(&selector);
            let bad = vertical_tokens(line)
                .into_iter()
                .any(|token| !(SPACING_GRID.contains(&token) || fine && token == "2px"));
            if bad {
                found.push(line.to_string());
            }
        }
    }
    found
}

#[test]
fn vertical_spacing_uses_the_20px_grid() {
    let css = css();
    assert_eq!(vertical_violations(&css), Vec::<String>::new());
}

#[test]
fn vertical_violations_flag_off_grid_values_in_vertical_positions_only() {
    let cell = "r-prose th,\nr-prose td";
    for (selector, line, flagged) in [
        ("a", "margin: 0.25rem 0;", true),
        ("a", "padding: 0.25rem 1ch;", true),
        ("a", "margin: 0.5rem 0;", true),
        ("a", "padding: 7px 1ch;", true),
        ("a", "margin: 1px 2px 3px 4px;", true),
        ("a", "margin: 0 2px 3px 4px;", true),
        ("a", "margin: 0 2px 0 4px;", false),
        ("a", "padding: 1px 2px 3px;", true),
        ("a", "padding: 0 2px 3px;", true),
        ("a", "padding: 0 2px 10px;", false),
        ("a", "padding: 1px 2px;", true),
        ("a", "padding: 0 2px;", false),
        ("a", "margin: 5px;", true),
        ("a", "margin-block: 1px 2px;", true),
        ("a", "margin-block: 0 2px;", true),
        ("a", "margin: 20px 0 10px;", false),
        ("a", "padding: 0 2ch;", false),
        ("a", "margin-inline-start: 1ch;", false),
        ("a", "color: red;", false),
        (cell, "padding: 2px 0;", false),
        ("main", "padding: 2px 0;", true),
    ] {
        let found = vertical_violations(&format!("\n{selector} {{\n  {line}\n}}\n"));
        let expected: &[&str] = if flagged { &[line] } else { &[] };
        assert_eq!(found, expected, "{selector}: {line}");
    }
}
