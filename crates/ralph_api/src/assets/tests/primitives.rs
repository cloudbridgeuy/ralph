use super::*;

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
