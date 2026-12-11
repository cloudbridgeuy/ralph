use super::*;

#[test]
fn the_stylesheet_styles_every_primitive() {
    let css = css();
    for tag in [
        "r-box",
        "r-rule",
        "r-table",
        "r-kv",
        "r-pill",
        "r-status",
        "r-empty",
        "r-error",
        "r-spinner",
        "r-spark",
        "r-graph",
    ] {
        assert!(css.contains(&format!("\n{tag}")), "{tag}");
    }
}

#[test]
fn spark_baseline_area_and_last_point_use_existing_roles() {
    let css = css();
    assert_declares(&css, "r-spark .base", "stroke: var(--r-line-strong);");
    assert_declares(&css, "r-spark .area", "fill: var(--r-hover);");
    assert!(!rule_body(&css, "r-spark .area")
        .unwrap()
        .contains("fill-opacity"));
    assert_declares(&css, "r-spark .area", "stroke: none;");
    assert_declares(&css, "r-spark .last", "fill: var(--r-accent);");
    assert_declares(&css, "r-spark .last", "stroke: none;");
}

#[test]
fn spark_last_value_is_bold_and_bars_use_muted_with_an_accent_highlight() {
    let css = css();
    assert_declares(&css, "r-spark b", "font-weight: 600;");
    assert_declares(&css, "r-spark b", "color: var(--r-ink-strong);");
    assert_declares(&css, "r-spark .bar", "fill: var(--r-muted);");
    assert_declares(&css, "r-spark .bar", "stroke: none;");
    assert_declares(&css, "r-spark .bar.hi", "fill: var(--r-accent);");
}

#[test]
fn the_stylesheet_has_the_three_box_shapes_and_two_pill_shapes() {
    let css = css();
    for selector in [
        "r-box[shape=\"square\"]",
        "r-box[shape=\"round\"]",
        "r-box[shape=\"heavy\"]",
        "r-pill[shape=\"square\"]",
        "r-pill[shape=\"round\"]",
    ] {
        assert!(css.contains(selector), "{selector}");
    }
}

#[test]
fn the_stylesheet_has_a_rule_for_every_tone() {
    let css = css();
    for tone in ["ok", "bad", "warn", "info", "accent", "neutral"] {
        assert!(css.contains(&format!("r-pill[tone=\"{tone}\"]")), "{tone}");
        assert!(
            css.contains(&format!("r-status[tone=\"{tone}\"]")),
            "{tone}"
        );
    }
}

#[test]
fn the_spinner_ring_has_no_css_delay_so_the_script_delay_is_the_only_one() {
    let css = css();
    let rule = rule_body(&css, "r-spinner::before").unwrap();
    assert!(
        rule.contains("animation: r-spin 800ms linear infinite;"),
        "{rule}"
    );
    for selector in ["r-spinner", "r-spinner::before"] {
        let rule = rule_body(&css, selector).unwrap();
        assert!(!rule.contains("200ms"), "{rule}");
        assert!(!rule.contains("animation-delay"), "{rule}");
    }
    assert!(!css.contains("r-show"));
}

#[test]
fn reduced_motion_turns_the_spinner_animation_off() {
    let css = css();
    let media = css
        .split("@media (prefers-reduced-motion: reduce)")
        .nth(1)
        .unwrap();
    assert!(media.contains("r-spinner::before"));
    assert!(media.contains("animation: none"));
}

#[test]
fn reduced_motion_mark_has_no_animation_and_no_delay() {
    let css = css();
    let media = css
        .split("@media (prefers-reduced-motion: reduce)")
        .nth(1)
        .unwrap();
    let rule = rule_body(media, "  r-spinner::before").unwrap();
    assert!(rule.contains("animation: none;"), "{rule}");
    assert!(!rule.contains("200ms"), "{rule}");
}

#[test]
fn reduced_motion_replaces_the_spinner_ring_with_a_static_mark() {
    let css = css();
    let media = css
        .split("@media (prefers-reduced-motion: reduce)")
        .nth(1)
        .unwrap();
    let rule = rule_body(media, "  r-spinner::before").unwrap();
    assert!(rule.contains("content: \""), "{rule}");
    assert!(!rule.contains("content: \"\""), "{rule}");
    assert!(rule.contains("border: 0"), "{rule}");
    assert!(rule.contains("var(--r-accent)"), "{rule}");
}

#[test]
fn the_spinner_ring_is_12px_in_the_accent_colour() {
    let css = css();
    let rule = rule_body(&css, "r-spinner::before").unwrap();
    assert!(rule.contains("width: 12px;"), "{rule}");
    assert!(
        rule.contains("border-top-color: var(--r-accent);"),
        "{rule}"
    );
}

#[test]
fn the_script_delays_the_spinner_200ms_and_passes_a_label() {
    let js = script();
    assert!(js.contains("const SPINNER_DELAY_MS = 200;"));
    assert!(js.contains("function delayedSpinner(host, label)"));
    assert!(!js.contains("delayedSpinner(row)"));
    assert!(!js.contains("delayedSpinner(group)"));
    assert!(!js.contains("delayedSpinner(main)"));
    assert!(js.contains(
        "delayedSpinner(main, list ? \"Loading \" + list.name.toLowerCase() + \"\\u2026\" : config ? \"Loading config\\u2026\" : \"Loading memory\\u2026\")"
    ));
}

#[test]
fn every_spinner_label_in_the_script_ends_with_an_ellipsis() {
    let js = script();
    let calls: Vec<&str> = js
        .lines()
        .filter(|line| line.contains("delayedSpinner(") && !line.contains("function "))
        .collect();
    assert_eq!(calls.len(), 5);
    for call in calls {
        let labels = call.split('"').skip(1).step_by(2);
        for label in labels.filter(|label| label.trim() != "Loading") {
            assert!(label.ends_with("\\u2026"), "{call}");
        }
        assert!(call.contains("\\u2026"), "{call}");
    }
}

#[test]
fn the_stylesheet_has_the_two_theme_columns_and_no_unused_hidden_text_class() {
    let css = css();
    assert!(css.contains(".columns"));
    assert!(css.contains("[data-theme]"));
    assert!(!css.contains(".sr-only"));
}

#[test]
fn the_stylesheet_paints_only_with_tokens() {
    let css = css();
    assert!(!css.contains("style="));
    assert!(!css.contains(" #"));
    assert!(!css.contains("rgb(") && !css.contains("rgba("));
}

const UNSTYLED_SCOPES: [&str; 2] = ["source", "meta"];

fn scope_heads(html: &str) -> Vec<String> {
    html.split("<span class=\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .filter_map(|classes| classes.split(' ').next())
        .filter(|class| class.starts_with("t-"))
        .map(str::to_string)
        .collect()
}

#[test]
fn scope_heads_are_the_first_class_of_each_span() {
    let html = "<span class=\"t-a t-b\">x<span class=\"t-c\">y</span></span><span class=\"u\">";
    assert_eq!(scope_heads(html), vec!["t-a", "t-c"]);
}

#[test]
fn the_stylesheet_maps_every_scope_in_the_rust_sample() {
    let css = std::str::from_utf8(bytes_of("/assets/app.css")).unwrap();
    let sample = include_str!("../../../tests/golden/render/code_rust.html");
    let heads = scope_heads(sample);
    assert!(!heads.is_empty());
    for head in heads {
        let name = head.trim_start_matches("t-");
        let mapped = css.contains(&format!(".{head}"));
        assert!(
            mapped || UNSTYLED_SCOPES.contains(&name),
            "{head} has no rule"
        );
    }
}

#[test]
fn the_stylesheet_styles_prose_and_code() {
    let css = std::str::from_utf8(bytes_of("/assets/app.css")).unwrap();
    for tag in ["r-prose", "r-code"] {
        assert!(css.contains(tag), "{tag}");
    }
    assert!(css.contains("r-code pre:focus-visible"));
}

#[test]
fn the_stylesheet_has_no_data_uri() {
    assert!(!css().contains("data:"));
}

#[test]
fn graph_tones_use_the_role_tokens_and_dashes_mark_the_parked_lane() {
    let css = css();
    assert_declares(&css, "r-graph .ln.plain", "stroke: var(--r-muted);");
    assert_declares(&css, "r-graph .nd.plain", "stroke: var(--r-ink);");
    assert_declares(&css, "r-graph .nd.full.plain", "fill: var(--r-ink);");
    for tone in ["ok", "warn", "bad"] {
        let stroke = format!("stroke: var(--r-{tone});");
        assert_declares(&css, &format!("r-graph .ln.{tone}"), &stroke);
    }
    assert_declares(&css, "r-graph .nd.warn", "stroke: var(--r-warn);");
    assert_declares(&css, "r-graph .nd.ok", "stroke: var(--r-ok);");
    assert_declares(&css, "r-graph .nd.full.ok", "fill: var(--r-ok);");
    assert_declares(&css, "r-graph .arrow.ok", "fill: var(--r-ok);");
    assert_declares(&css, "r-graph .ln", "stroke-width: 1.5;");
    assert_declares(&css, "r-graph .nd", "fill: var(--r-bg);");
    assert_declares(&css, "r-graph .ln.warn.h", "stroke-dasharray: 2 2;");
}

fn emitted_graph_class_sets() -> Vec<Vec<String>> {
    use crate::render::graph_svg;
    use crate::threads::cells::{lane_cells, Lane};
    let mut sets: Vec<Vec<String>> = Vec::new();
    for (lane, last) in [
        Lane::Head,
        Lane::Open,
        Lane::Parked,
        Lane::Merged,
        Lane::Dropped,
    ]
    .into_iter()
    .flat_map(|lane| [(lane, false), (lane, true)])
    {
        let svg = graph_svg(&lane_cells(lane, last));
        for chunk in svg.split("class=\"").skip(1) {
            let classes = chunk.split('"').next().unwrap();
            let set: Vec<String> = classes.split(' ').map(str::to_string).collect();
            if !sets.contains(&set) {
                sets.push(set);
            }
        }
    }
    sets
}

fn graph_rule_compounds(css: &str) -> Vec<Vec<String>> {
    css.lines()
        .filter(|line| line.starts_with("r-graph .") && line.ends_with(" {"))
        .map(|line| {
            let compound = line["r-graph ".len()..line.len() - 2].trim();
            compound
                .split('.')
                .filter(|class| !class.is_empty())
                .map(str::to_string)
                .collect()
        })
        .collect()
}

#[test]
fn the_graph_has_no_clip_rule() {
    let css = css();
    assert!(!css.contains("r-graph[clip]"));
}

#[test]
fn every_graph_class_the_server_emits_has_a_rule() {
    let css = css();
    let emitted = emitted_graph_class_sets();
    let compounds = graph_rule_compounds(&css);
    assert!(!emitted.is_empty());
    for class in emitted.iter().flatten() {
        assert!(
            compounds.iter().any(|compound| compound.contains(class)),
            "no rule for {class}"
        );
    }
}

#[test]
fn every_graph_rule_matches_a_class_set_the_server_emits() {
    let css = css();
    let emitted = emitted_graph_class_sets();
    let compounds = graph_rule_compounds(&css);
    assert!(!compounds.is_empty());
    for compound in compounds {
        let used = emitted
            .iter()
            .any(|set| compound.iter().all(|class| set.contains(class)));
        assert!(used, "nothing emits {compound:?}");
    }
}

#[test]
fn graph_hollow_nodes_take_the_row_fill() {
    let css = css();
    assert!(css.contains("tr:hover r-graph .nd:not(.full)"));
    assert!(css.contains("tr[aria-selected=\"true\"] r-graph .nd:not(.full)"));
}

#[test]
fn table_state_rows_add_no_width_fill_the_cell_and_wrap() {
    let css = css();
    let selector = "r-table td.state > *";
    assert_declares(&css, selector, "width: 0;");
    assert_declares(&css, selector, "min-width: 100%;");
    assert_declares(&css, selector, "white-space: normal;");
}

#[test]
fn the_spinner_is_in_the_page_before_its_label_is_set() {
    let js = script();
    assert!(js.contains(
        "  host.appendChild(spinner);\n  const timer = setTimeout(() => (text.textContent = label), SPINNER_DELAY_MS);"
    ));
}

#[test]
fn every_colour_role_has_a_swatch_rule() {
    let css = css();
    for role in crate::roles::role_names() {
        assert_declares(
            &css,
            &format!(".swatch[data-role=\"{role}\"]"),
            &format!("background: var(--r-{role});"),
        );
    }
}

#[test]
fn the_spinner_ring_hides_until_the_label_arrives() {
    assert_declares(
        &css(),
        "r-spinner:has(> span:empty)::before",
        "display: none;",
    );
}

#[test]
fn code_frames_have_a_caption_grid_and_independent_line_counters() {
    let css = css();
    assert_declares(&css, "[data-code-frame]", "display: grid;");
    assert_declares(
        &css,
        "[data-code-frame]",
        "grid-template-columns: max-content minmax(0, 1fr);",
    );
    assert_declares(
        &css,
        "[data-code-frame]",
        "border: 1px solid var(--r-line-strong);",
    );
    assert_declares(&css, "[data-code-frame]", "background: var(--r-surface);");
    assert_declares(
        &css,
        "[data-code-frame] > figcaption",
        "position: absolute;",
    );
    assert_declares(
        &css,
        "[data-code-frame] > [aria-hidden]",
        "counter-reset: code-line;",
    );
    assert_declares(
        &css,
        "[data-code-frame] > [aria-hidden]",
        "user-select: none;",
    );
    assert_declares(
        &css,
        "[data-code-frame] > [aria-hidden] > i::before",
        "counter-increment: code-line;",
    );
    assert_declares(
        &css,
        "[data-code-frame] > [aria-hidden] > i::before",
        "content: counter(code-line);",
    );
    assert_declares(&css, "[data-code-frame] > r-code", "min-width: 0;");
    assert_declares(
        &css,
        "r-code pre:focus-visible",
        "outline: 2px solid var(--r-accent);",
    );
}
