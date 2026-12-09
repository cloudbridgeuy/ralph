use super::web_colour::find_web_violations;

const JS: &str = "crates/ralph_api/assets/app.js";
const CSS: &str = "crates/ralph_api/assets/css/base.css";
const HTML: &str = "crates/ralph_api/assets/index.html";

const CORPUS: &[(&str, &str, &str)] = &[
    (
        "GUZ-1965 M1",
        JS,
        "if (ok) /[//]/.test(s) && (el.style.color = \"#fff\");\n",
    ),
    (
        "GUZ-1965 M2",
        JS,
        "if (ok) /[/*]/.test(s) && (el.style.color = \"#fff\");\n",
    ),
    (
        "GUZ-1965 M3",
        JS,
        "if (ok) /\"/.test(s) && (u = \"//\", el.style.color = \"#fff\");\n",
    ),
    (
        "GUZ-1965 L1",
        JS,
        "x = `${\"`\"}` + \"//\"; el.style.color = \"#fff\";\n",
    ),
    (
        "GUZ-1965 L2",
        JS,
        "x = i++ / m[`\\n//`]; el.style.color = \"#fff\";\n",
    ),
    (
        "GUZ-1965 L3",
        CSS,
        ".a\\\" { content: \"/*\"; color: #fff }\n",
    ),
    (
        "GUZ-1965 L4",
        CSS,
        "background: url(\"a\\\")/*\"); color: #fff;\n",
    ),
    (
        "GUZ-1826 1",
        JS,
        "x = i++ / 2; u = \"/\"; v = \"//\"; el.style.color = \"#fff\";\n",
    ),
    (
        "GUZ-1826 1 of",
        JS,
        "x = of / 2; u = \"/\"; v = \"//\"; el.style.color = \"#fff\";\n",
    ),
    (
        "GUZ-1826 2",
        JS,
        "if (ok) /\\/\\//.test(s) && (el.style.color = \"#fff\");\n",
    ),
    (
        "GUZ-1826 3",
        JS,
        "el.style.color = new URL(base, c || \"#fff\");\n",
    ),
    ("GUZ-1826 4", CSS, "background: url(a/*\n color:#fff; */\n"),
    (
        "GUZ-1965 L3 statements",
        CSS,
        ".x { content: \"\\\"{\"; color: #fff }\n.y { margin: 0 }\n",
    ),
    (
        "GUZ-1790 5",
        CSS,
        "a { color: color-mix(in red, var(--r-a), var(--r-b)); }\n",
    ),
    (
        "GUZ-1790 5 words",
        CSS,
        "a { color: color-mix(in foo bar, var(--r-a), var(--r-b)); }\n",
    ),
    (
        "HTML text block opener",
        HTML,
        "<p>see a/*b</p>\n<p style=\"color:#fff\">y</p>\n",
    ),
    (
        "HTML script regex",
        HTML,
        "<script>x = /[/*]/; el.style.color = \"#fff\";</script>\n",
    ),
    (
        "HTML script URL",
        HTML,
        "<script>el.style.color = new URL(base, c || \"#fff\");</script>\n",
    ),
];

fn shows_a_raw_colour(path: &str, text: &str) -> bool {
    find_web_violations(path, text).iter().any(|v| {
        ["raw hex colour", "named colour", "colour function"]
            .iter()
            .any(|kind| v.reason.starts_with(kind))
    })
}

#[test]
fn every_ticket_input_still_shows_its_colour() {
    let hidden: Vec<&str> = CORPUS
        .iter()
        .filter(|(_, path, text)| !shows_a_raw_colour(path, text))
        .map(|(item, _, _)| *item)
        .collect();
    assert_eq!(hidden, Vec::<&str>::new());
}

#[test]
fn a_comment_after_an_ambiguous_slash_is_scanned_not_stripped() {
    assert!(shows_a_raw_colour(
        JS,
        "x = f(a) / 2; // el.style.color = \"#fff\";\n"
    ));
}

#[test]
fn a_css_escaped_quote_inside_a_string_does_not_turn_a_declaration_into_a_selector() {
    assert!(shows_a_raw_colour(
        CSS,
        ".x { content: \"\\\"{\"; color: #fff }\n.y { margin: 0 }\n"
    ));
}

#[test]
fn a_colour_mix_with_an_unknown_colour_space_is_flagged() {
    assert!(shows_a_raw_colour(
        CSS,
        "a { color: color-mix(in red, var(--r-a), var(--r-b)); }\n"
    ));
}

#[test]
fn a_token_colour_mix_in_a_real_colour_space_passes() {
    for space in ["srgb", "oklab", "xyz-d65", "oklch longer hue", "hsl"] {
        let text = format!("a {{ color: color-mix(in {space}, var(--r-a), var(--r-b)); }}\n");
        assert!(find_web_violations(CSS, &text).is_empty(), "{space}");
    }
}
