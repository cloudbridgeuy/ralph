use crate::render::{
    empty, empty_next, error, error_with, escape, frame, kv, kv_inline, kv_sourced, pill,
    pill_with, render_code, render_markdown, rule, spark_bars_svg, spark_svg, spinner, status,
    table, table_marked, table_state, ErrorParts, Icon, PillShape, PillVariant, RowMark, Shape,
    Tone,
};
use crate::roles::role_names;
use fixture::{parse, Fixture};

mod fixture;
mod graph;
mod tree;

const TONES: [Tone; 6] = [
    Tone::Ok,
    Tone::Bad,
    Tone::Warn,
    Tone::Info,
    Tone::Accent,
    Tone::Neutral,
];
const ICONS: [Icon; 6] = [
    Icon::Check,
    Icon::Cross,
    Icon::Warning,
    Icon::Info,
    Icon::Dot,
    Icon::Pause,
];

const PROSE_SPARSE: &str = "A short **note** with a [link](https://example.com).";
const PROSE_DENSE: &str = "# Heading\n\n## Second\n\nText with *emphasis*, ~~strike~~ and `inline code`.\n\n- one\n- two\n  - nested\n\n1. first\n2. second\n\n- [x] done\n- [ ] open\n\n> A quote.\n\n| day | turns |\n|-----|-------|\n| mon | 3 |\n\n[site](https://example.com)\n";
const CODE_SPARSE: &str = "let x = 1;\n";
const CODE_DENSE: &str = "// sum the costs\nfn total(costs: &[f64]) -> f64 {\n    let mut sum = 0.0;\n    for cost in costs {\n        sum += cost;\n    }\n    sum\n}\n\nconst LABEL: &str = \"total\";\n";
const CODE_DIFF: &str = "--- a/file\n+++ b/file\n@@ -1 +1 @@\n-old\n+new\n";

fn state(name: &str, html: &str) -> String {
    format!("<div class=\"state\"><h4>{name}</h4>{html}</div>")
}

fn group(tag: &str, states: &[(&str, String)]) -> String {
    let body: String = states
        .iter()
        .map(|(name, html)| state(name, html))
        .collect();
    format!("<div class=\"group\"><h3>{tag}</h3>{body}</div>")
}

fn text(content: &str) -> String {
    format!("<p>{}</p>", escape(content))
}

fn pairs(rows: &[(String, u64)]) -> Vec<(String, String)> {
    rows.iter()
        .map(|(name, value)| (name.clone(), value.to_string()))
        .collect()
}

fn borrowed(rows: &[(String, String)]) -> Vec<(&str, &str)> {
    rows.iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect()
}

fn first_title(fixture: &Fixture) -> &str {
    fixture.titles.first().map_or("untitled", String::as_str)
}

fn cost_rows(fixture: &Fixture) -> Vec<Vec<String>> {
    fixture
        .costs
        .iter()
        .map(|(day, turns, cost)| vec![day.clone(), turns.to_string(), cost.to_string()])
        .collect()
}

const MARKS: [(usize, RowMark); 3] = [
    (
        1,
        RowMark {
            selected: true,
            open: false,
        },
    ),
    (
        2,
        RowMark {
            selected: false,
            open: true,
        },
    ),
    (
        3,
        RowMark {
            selected: true,
            open: true,
        },
    ),
];

fn marked_rows() -> usize {
    MARKS.iter().map(|(at, _)| at + 1).max().unwrap_or(0)
}

fn table_marked_html(headers: &[&str], rows: &[Vec<String>]) -> String {
    let cells: Vec<Vec<&str>> = rows
        .iter()
        .map(|row| row.iter().map(String::as_str).collect())
        .collect();
    table_marked(headers, &cells, &MARKS)
}

fn table_html(headers: &[&str], rows: &[Vec<String>]) -> String {
    let cells: Vec<Vec<&str>> = rows
        .iter()
        .map(|row| row.iter().map(String::as_str).collect())
        .collect();
    table(headers, &cells)
}

fn boxes(fixture: &Fixture) -> String {
    let long = &fixture.very_long_title;
    group(
        "r-box",
        &[
            ("empty", frame(Shape::Square, None, "", None)),
            (
                "sparse",
                frame(
                    Shape::Round,
                    Some(first_title(fixture)),
                    &text("one line"),
                    None,
                ),
            ),
            (
                "dense",
                frame(
                    Shape::Heavy,
                    Some("Counts"),
                    &kv(&borrowed(&pairs(&fixture.counts))),
                    None,
                ),
            ),
            (
                "aside",
                frame(
                    Shape::Round,
                    Some("Usage"),
                    &text("one line"),
                    Some(&escape("3 items")),
                ),
            ),
            (
                "error",
                frame(
                    Shape::Square,
                    Some("Failed"),
                    &error("could not load"),
                    None,
                ),
            ),
            (
                "very-long",
                frame(Shape::Square, Some(long), &text(long), None),
            ),
        ],
    )
}

fn rules() -> String {
    group("r-rule", &[("sparse", rule())])
}

fn tables(fixture: &Fixture) -> String {
    let headers = ["day", "turns", "cost"];
    let rows = cost_rows(fixture);
    let one = rows.iter().take(1).cloned().collect::<Vec<_>>();
    let long = vec![vec![fixture.very_long_title.clone(); 3]];
    group(
        "r-table",
        &[
            ("empty", table_state(&headers, &empty("No rows yet"))),
            (
                "loading",
                table_state(&headers, &spinner("Loading rows\u{2026}")),
            ),
            ("sparse", table_html(&headers, &one)),
            ("dense", table_html(&headers, &rows)),
            (
                "selected",
                table_marked_html(&headers, &rows[..rows.len().min(marked_rows())]),
            ),
            (
                "error",
                table_state(&headers, &error("could not load rows")),
            ),
            ("very-long", table_html(&headers, &long)),
        ],
    )
}

fn kvs(fixture: &Fixture) -> String {
    let long = fixture.very_long_title.as_str();
    let counts = pairs(&fixture.counts);
    let mut all = counts.clone();
    all.extend(pairs(&fixture.durations));
    group(
        "r-kv",
        &[
            ("empty", kv(&[])),
            ("sparse", kv(&borrowed(&counts)[..counts.len().min(2)])),
            ("dense", kv(&borrowed(&all))),
            ("error", error("could not load pairs")),
            ("very-long", kv(&[(long, long)])),
            ("source", kv_sourced(&sourced_rows(&counts))),
            ("two", kv(&borrowed(&counts))),
            ("inline", kv_inline(&borrowed(&counts))),
        ],
    )
}

fn sourced_rows(rows: &[(String, String)]) -> Vec<(&str, &str, &str)> {
    rows.iter()
        .enumerate()
        .map(|(index, (name, value))| {
            let source = if index % 2 == 0 {
                "default"
            } else {
                "config.toml"
            };
            (name.as_str(), value.as_str(), source)
        })
        .collect()
}

fn pills(fixture: &Fixture) -> String {
    let dense: String = TONES
        .iter()
        .enumerate()
        .flat_map(|(i, tone)| {
            [PillShape::Square, PillShape::Round]
                .into_iter()
                .map(move |shape| (i, *tone, shape))
        })
        .map(|(i, tone, shape)| pill(tone, shape, Some(ICONS[i % ICONS.len()]), tone.as_str()))
        .collect();
    group(
        "r-pill",
        &[
            ("empty", pill(Tone::Info, PillShape::Square, None, "")),
            (
                "sparse",
                pill(
                    Tone::Ok,
                    PillShape::Round,
                    Some(Icon::Check),
                    first_title(fixture),
                ),
            ),
            ("dense", dense),
            (
                "outline",
                pill_with(
                    PillVariant::Outline,
                    Tone::Info,
                    PillShape::Round,
                    Some(Icon::Info),
                    "queued",
                ),
            ),
            (
                "error",
                pill(Tone::Bad, PillShape::Square, Some(Icon::Cross), "failed"),
            ),
            (
                "very-long",
                pill(
                    Tone::Accent,
                    PillShape::Round,
                    None,
                    &fixture.very_long_title,
                ),
            ),
        ],
    )
}

fn statuses(fixture: &Fixture) -> String {
    let dense: String = TONES
        .iter()
        .map(|tone| status(*tone, tone.as_str()))
        .collect();
    group(
        "r-status",
        &[
            ("empty", status(Tone::Warn, "")),
            ("sparse", status(Tone::Ok, first_title(fixture))),
            ("dense", dense),
            ("error", status(Tone::Bad, "disk full")),
            ("very-long", status(Tone::Info, &fixture.very_long_title)),
        ],
    )
}

fn empties(fixture: &Fixture) -> String {
    group(
        "r-empty",
        &[
            ("empty", empty("")),
            (
                "sparse",
                empty_next("No sessions yet", "Start a chat to see one here"),
            ),
            ("very-long", empty(&fixture.very_long_title)),
        ],
    )
}

fn errors(fixture: &Fixture) -> String {
    group(
        "r-error",
        &[
            ("empty", error("")),
            (
                "error",
                error_with(&ErrorParts {
                    what: "Could not read the store",
                    why: Some("the store is locked by another process"),
                    status: Some(503),
                    next: Some("Retry"),
                    compact: false,
                }),
            ),
            ("very-long", error(&fixture.very_long_title)),
        ],
    )
}

fn spinners() -> String {
    group(
        "r-spinner",
        &[("sparse", spinner("Loading memory\u{2026}"))],
    )
}

const COST_LABEL: &str = "daily cost in USD";

fn sparks(fixture: &Fixture) -> String {
    let costs: Vec<f64> = fixture
        .costs
        .iter()
        .map(|(_, _, cost)| *cost as f64)
        .collect();
    let svg = |values: &[f64]| {
        spark_svg(values, 160.0, 24.0, COST_LABEL).unwrap_or_else(|| empty("No cost data"))
    };
    group(
        "r-spark",
        &[
            ("empty", svg(&[])),
            ("sparse", svg(&costs[..costs.len().min(3)])),
            ("dense", svg(&costs)),
            ("error", error("could not load the series")),
            ("very-long", svg(&costs.repeat(10))),
            (
                "bars",
                spark_bars_svg(&costs, 160.0, 24.0, COST_LABEL)
                    .unwrap_or_else(|| empty("No cost data")),
            ),
        ],
    )
}

fn proses(fixture: &Fixture) -> String {
    group(
        "r-prose",
        &[
            ("empty", render_markdown("")),
            ("sparse", render_markdown(PROSE_SPARSE)),
            ("dense", render_markdown(PROSE_DENSE)),
            ("error", error("could not render the text")),
            ("very-long", render_markdown(&fixture.very_long_title)),
        ],
    )
}

fn code_sample(lang: &str, source: &str) -> String {
    let source = source.replace("\r\n", "\n").replace('\r', "\n");
    let count = source.lines().count();
    let unit = if count == 1 { "line" } else { "lines" };
    let gutter = "<i></i>".repeat(count);
    let code = render_code(lang, &source);
    let lang = escape(lang);
    format!("<figure data-code-frame><figcaption><span>{lang}</span><span>{count} {unit}</span></figcaption><span aria-hidden=\"true\">{gutter}</span>{code}</figure>")
}

fn codes(fixture: &Fixture) -> String {
    group(
        "r-code",
        &[
            ("empty", code_sample("rust", "")),
            ("sparse", code_sample("rust", CODE_SPARSE)),
            (
                "dense",
                format!(
                    "{}{}",
                    code_sample("rust", CODE_DENSE),
                    code_sample("diff", CODE_DIFF)
                ),
            ),
            ("error", error("could not highlight the block")),
            ("very-long", code_sample("text", &fixture.very_long_title)),
        ],
    )
}

fn swatches() -> String {
    let items: String = role_names()
        .map(|role| format!("<li><span class=\"swatch\" data-role=\"{role}\" aria-hidden=\"true\"></span><code>--r-{role}</code></li>"))
        .collect();
    format!("<div class=\"group\"><h3>colour roles</h3><ul class=\"swatches\">{items}</ul></div>")
}

fn without_live_regions(html: &str) -> String {
    [
        " aria-live=\"polite\"",
        " role=\"status\"",
        " role=\"alert\"",
    ]
    .iter()
    .fold(html.to_string(), |html, attribute| {
        html.replace(attribute, "")
    })
}

fn theme_body(fixture: &Fixture) -> String {
    [
        swatches(),
        boxes(fixture),
        rules(),
        tables(fixture),
        kvs(fixture),
        tree::trees(&fixture.very_long_title),
        pills(fixture),
        statuses(fixture),
        graph::graphs(),
        empties(fixture),
        errors(fixture),
        spinners(),
        sparks(fixture),
        proses(fixture),
        codes(fixture),
    ]
    .concat()
}

fn column(theme: &str, body: &str) -> String {
    format!("<section data-theme=\"{theme}\" aria-label=\"{theme} theme\"><h2>{theme}</h2>{body}</section>")
}

pub(crate) fn page(fixture_json: &str) -> String {
    let body = match parse(fixture_json) {
        Ok(fixture) => theme_body(&fixture),
        Err(message) => error(&format!("catalogue fixture: {message}")),
    };
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<meta name=\"color-scheme\" content=\"dark light\">\n<title>ralph catalogue</title>\n<link rel=\"stylesheet\" href=\"/tokens.css\">\n<link rel=\"stylesheet\" href=\"/assets/app.css\">\n</head>\n<body>\n<a class=\"skip\" href=\"#main\">Skip to content</a>\n<h1 class=\"page-title\">ralph catalogue</h1>\n<header class=\"bar\">\n<span class=\"brand\">ralph web</span>\n<span class=\"note\">catalogue</span>\n</header>\n<nav class=\"nav\" aria-label=\"Screens\">\n<a href=\"/\">shell</a>\n</nav>\n<main id=\"main\" tabindex=\"-1\">\n<div class=\"columns\">\n{}\n{}\n</div>\n</main>\n</body>\n</html>\n",
        column("dark", &body),
        column("light", &without_live_regions(&body))
    )
}

#[cfg(test)]
mod tests {
    use super::{page, MARKS};

    const COMMITTED: &str = include_str!("../../fixtures/catalogue.json");
    const TAGS: [&str; 13] = [
        "r-box",
        "r-rule",
        "r-table",
        "r-kv",
        "r-pill",
        "r-status",
        "r-graph",
        "r-empty",
        "r-error",
        "r-spinner",
        "r-spark",
        "r-prose",
        "r-code",
    ];

    fn html() -> String {
        page(COMMITTED)
    }

    fn markup_only(html: &str) -> String {
        let mut out = String::new();
        let mut in_tag = false;
        let mut in_style = false;
        for c in html.chars() {
            match (in_tag, c) {
                (false, '<') => {
                    in_tag = true;
                    out.push(c);
                }
                (true, '>') => {
                    in_tag = false;
                    out.push(c);
                    in_style = out.rsplit('<').next().is_some_and(|tag| {
                        tag.get(..5)
                            .is_some_and(|name| name.eq_ignore_ascii_case("style"))
                    });
                }
                (true, _) => out.push(c),
                (false, _) if in_style => out.push(c),
                (false, _) => {}
            }
        }
        out
    }

    fn without_aria_labels(html: &str) -> String {
        let mut out = String::new();
        let mut rest = html;
        while let Some(start) = rest.find(" aria-label=\"") {
            out.push_str(&rest[..start]);
            let value = &rest[start + " aria-label=\"".len()..];
            rest = value.find('"').map_or("", |end| &value[end + 1..]);
        }
        out.push_str(rest);
        out
    }

    #[test]
    fn aria_label_values_are_dropped_before_the_colour_scan() {
        assert_eq!(
            without_aria_labels("<r-box aria-label=\"#abc\" a=\"b\">x</r-box>"),
            "<r-box a=\"b\">x</r-box>"
        );
        assert_eq!(without_aria_labels("<p>plain</p>"), "<p>plain</p>");
    }

    fn colour_hits(html: &str) -> Vec<String> {
        let html = &markup_only(&without_aria_labels(html));
        let mut hits = Vec::new();
        for (index, _) in html.match_indices('#') {
            let run = html[index + 1..]
                .chars()
                .take_while(char::is_ascii_hexdigit)
                .count();
            if matches!(run, 3 | 4 | 6 | 8) {
                hits.push(format!("hex at {index}"));
            }
        }
        for function in ["rgb(", "rgba(", "hsl(", "hsla(", "oklch(", "color-mix("] {
            if html.contains(function) {
                hits.push(function.to_string());
            }
        }
        for attribute in ["fill", "stroke", "color", "background"] {
            for (index, _) in html.match_indices(&format!(" {attribute}=\"")) {
                let rest = &html[index + attribute.len() + 3..];
                let value = rest.split('"').next().unwrap_or("");
                if value != "none" && value != "currentColor" {
                    hits.push(format!("{attribute}={value}"));
                }
            }
        }
        hits
    }

    #[test]
    fn the_table_examples_show_a_selected_row_and_an_open_row() {
        let html = html();
        assert!(html.contains("<tr aria-selected=\"true\">"));
        assert!(html.contains("<tr class=\"open\">"));
        assert!(html.contains("<tr class=\"open\" aria-selected=\"true\">"));
    }

    fn table_groups(html: &str) -> Vec<&str> {
        html.split("<h3>r-table</h3>")
            .skip(1)
            .map(|rest| rest.split("<div class=\"group\">").next().unwrap_or(rest))
            .collect()
    }

    #[test]
    fn the_marked_table_sample_keeps_every_mark() {
        let html = html();
        let groups = table_groups(&html);
        assert_eq!(groups.len(), html.matches("<section data-theme=").count());
        let selected = MARKS.iter().filter(|(_, mark)| mark.selected).count();
        let open = MARKS.iter().filter(|(_, mark)| mark.open).count();
        for group in groups {
            assert_eq!(group.matches("aria-selected=\"true\"").count(), selected);
            assert_eq!(group.matches("class=\"open\"").count(), open);
        }
    }

    #[test]
    fn text_that_looks_like_a_colour_is_not_a_colour() {
        assert!(colour_hits("<p>Fix PR #1234</p>").is_empty());
        assert!(colour_hits("<p>#abc and rgb(1,2,3)</p>").is_empty());
        assert!(colour_hits("<p>a fill=\"red\" b</p>").is_empty());
    }

    #[test]
    fn a_style_element_body_is_scanned_for_colours() {
        assert!(!colour_hits("<style>a { color: #fff; }</style>").is_empty());
        assert!(!colour_hits("<STYLE media=\"x\">a { color: #fff; }</STYLE>").is_empty());
        assert!(colour_hits("<style>a { color: red; }</style><p>#fff</p>").is_empty());
    }

    #[test]
    fn a_title_like_a_colour_does_not_fail_the_page() {
        let fixture = COMMITTED.replacen(
            "\"titles\": [",
            "\"titles\": [\"Fix PR #1234\", \"#abc\", ",
            1,
        );
        assert_ne!(fixture, COMMITTED);
        assert!(page(&fixture).contains("Fix PR #1234"));
        assert_eq!(colour_hits(&page(&fixture)), Vec::<String>::new());
    }

    #[test]
    fn the_page_has_a_skip_link_before_the_header_and_one_heading() {
        let html = html();
        let skip = html.find("<a class=\"skip\" href=\"#main\">").unwrap();
        assert!(skip < html.find("<header").unwrap());
        assert!(html.contains("<main id=\"main\" tabindex=\"-1\">"));
        assert_eq!(html.matches("<h1 class=\"page-title\"").count(), 1);
        assert!(html.contains("<h1 class=\"page-title\">ralph catalogue</h1>"));
    }

    #[test]
    fn two_theme_columns_dark_then_light() {
        let html = html();
        let dark = html.find("<section data-theme=\"dark\"").unwrap();
        let light = html.find("<section data-theme=\"light\"").unwrap();
        assert!(dark < light);
        assert_eq!(html.matches("<section data-theme=").count(), 2);
    }

    #[test]
    fn every_primitive_is_rendered_in_both_themes() {
        let html = html();
        for tag in TAGS {
            assert!(
                html.matches(&format!("<{tag}")).count() >= 2,
                "{tag} missing"
            );
        }
    }

    #[test]
    fn every_state_is_labelled_in_both_themes() {
        let html = html();
        for state in ["empty", "sparse", "dense", "error", "very-long"] {
            assert_eq!(
                html.matches(&format!("<h4>{state}</h4>")).count() % 2,
                0,
                "{state}"
            );
            assert!(html.contains(&format!("<h4>{state}</h4>")), "{state}");
        }
    }

    #[test]
    fn the_page_has_no_inline_style() {
        assert!(!html().contains("style="));
    }

    #[test]
    fn the_page_has_no_raw_colour() {
        assert_eq!(colour_hits(&html()), Vec::<String>::new());
    }

    #[test]
    fn the_colour_scan_catches_what_it_should() {
        assert!(!colour_hits("<p title=\"#fff\">x</p>").is_empty());
        assert!(!colour_hits("<p class=\"rgb(1,2,3)\">x</p>").is_empty());
        assert!(!colour_hits("<path fill=\"red\"/>").is_empty());
        assert!(colour_hits("<path fill=\"none\" stroke=\"currentColor\"/>").is_empty());
        assert!(colour_hits("a &#39; b").is_empty());
    }

    #[test]
    fn the_page_links_the_shared_stylesheets_and_back_to_the_shell() {
        let html = html();
        assert!(html.starts_with("<!doctype html>"));
        assert!(html.contains("<link rel=\"stylesheet\" href=\"/tokens.css\">"));
        assert!(html.contains("<link rel=\"stylesheet\" href=\"/assets/app.css\">"));
        assert!(html.contains("<a href=\"/\">shell</a>"));
        assert!(!html.contains("<script"));
    }

    #[test]
    fn a_bad_fixture_gives_an_error_page_and_still_two_columns() {
        let html = page("not json");
        assert!(html.contains("<r-error role=\"alert\">"));
        assert_eq!(html.matches("<section data-theme=").count(), 2);
    }

    #[test]
    fn hostile_fixture_text_is_escaped() {
        let text = r#"{"schema":1,"titles":["<script>alert(1)</script>"],"very_long_title_derived":"<b onclick=\"x\">","counts":{},"durations_ms":{},"cost_series_usd":[]}"#;
        let html = page(text);
        assert!(!html.contains("<script"));
        assert!(!html.contains("<b onclick"));
        assert!(html.contains("&lt;script&gt;"));
    }

    #[test]
    fn an_empty_series_renders_the_empty_state_for_the_sparkline() {
        let text = r#"{"schema":1,"titles":[],"very_long_title_derived":"v","counts":{},"durations_ms":{},"cost_series_usd":[]}"#;
        let html = page(text);
        assert!(!html.contains("<r-spark"));
        assert!(html.contains("<r-empty>"));
    }

    fn group_html(html: &str, tag: &str) -> Vec<String> {
        let marker = format!("<div class=\"group\"><h3>{tag}</h3>");
        html.split(&marker)
            .skip(1)
            .map(|rest| {
                rest.split("<div class=\"group\">")
                    .next()
                    .unwrap_or("")
                    .split("</section>")
                    .next()
                    .unwrap_or("")
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn prose_and_code_show_five_states_in_both_columns() {
        let html = html();
        for tag in ["r-prose", "r-code"] {
            let groups = group_html(&html, tag);
            assert_eq!(groups.len(), 2, "{tag}");
            for group in groups {
                let names: Vec<&str> = group
                    .split("<h4>")
                    .skip(1)
                    .filter_map(|part| part.split("</h4>").next())
                    .collect();
                assert_eq!(
                    names,
                    ["empty", "sparse", "dense", "error", "very-long"],
                    "{tag}"
                );
                assert!(group.contains(&format!("<{tag}")), "{tag}");
            }
        }
    }

    #[test]
    fn the_code_samples_are_highlighted() {
        assert!(html().contains("class=\"t-"));
    }

    #[test]
    fn code_samples_have_labelled_frames_and_line_gutters_in_both_themes() {
        let html = html();
        let groups = group_html(&html, "r-code");
        assert_eq!(groups.len(), 2);
        for group in groups {
            for (state, frames) in [
                ("empty", vec![("rust", 0)]),
                ("sparse", vec![("rust", 1)]),
                ("dense", vec![("rust", 10), ("diff", 5)]),
                ("very-long", vec![("text", 1)]),
            ] {
                let sample = group.split(&format!("<h4>{state}</h4>")).nth(1).unwrap();
                let sample = sample.split("<h4>").next().unwrap();
                assert_eq!(
                    sample.matches("<figure data-code-frame>").count(),
                    frames.len(),
                    "{state}"
                );
                assert_eq!(sample.matches("<r-code").count(), frames.len(), "{state}");
                for (lang, count) in frames {
                    let unit = if count == 1 { "line" } else { "lines" };
                    let prefix = format!("<figure data-code-frame><figcaption><span>{lang}</span><span>{count} {unit}</span></figcaption><span aria-hidden=\"true\">{}</span><r-code data-lang=\"{lang}\"><pre tabindex=\"0\"><code translate=\"no\">", "<i></i>".repeat(count));
                    assert!(sample.contains(&prefix), "{state} {lang}");
                }
                assert_eq!(
                    sample.matches("</code></pre></r-code></figure>").count(),
                    sample.matches("<r-code").count(),
                    "{state}"
                );
                if state == "dense" {
                    assert!(sample.contains("class=\"t-"));
                    assert!(sample.contains("t-inserted t-diff"));
                    assert!(sample.contains("t-deleted t-diff"));
                }
            }
            let error = group
                .split("<h4>error</h4>")
                .nth(1)
                .unwrap()
                .split("<h4>")
                .next()
                .unwrap();
            assert!(error.contains("<r-error"));
            assert!(!error.contains("<figure data-code-frame>"));
            assert!(!error.contains("<r-code"));
        }
    }

    const LIVE: [&str; 3] = [
        " aria-live=\"polite\"",
        " role=\"status\"",
        " role=\"alert\"",
    ];

    fn columns(html: &str) -> (&str, &str) {
        html.split_once("<section data-theme=\"light\"").unwrap()
    }

    #[test]
    fn the_sparkline_label_names_daily_cost_in_usd() {
        assert!(html().contains("aria-label=\"daily cost in USD: min "));
    }

    #[test]
    fn the_light_column_has_no_live_regions() {
        let html = html();
        let (_, light) = columns(&html);
        for attribute in LIVE {
            assert!(!light.contains(attribute), "{attribute}");
        }
    }

    #[test]
    fn the_dark_column_keeps_every_live_region() {
        let html = html();
        let (dark, _) = columns(&html);
        for attribute in LIVE {
            assert!(dark.contains(attribute), "{attribute}");
        }
    }

    #[test]
    fn each_theme_column_shows_a_swatch_for_every_colour_role() {
        let html = html();
        for role in [
            "bg",
            "ink",
            "ink-strong",
            "muted",
            "faint",
            "line",
            "line-strong",
            "surface",
            "hover",
            "accent",
            "selected",
            "ok",
            "warn",
            "info",
            "bad",
            "h1",
            "h2",
            "h3",
        ] {
            let swatch = format!("<span class=\"swatch\" data-role=\"{role}\"");
            assert_eq!(html.matches(&swatch).count(), 2, "{role}");
            assert!(html.contains(&format!("<code>--r-{role}</code>")), "{role}");
        }
    }
}
