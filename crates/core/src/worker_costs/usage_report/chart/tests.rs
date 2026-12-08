use super::*;
use crate::worker_costs::{Usd, NO_USAGE};

const HEADING: Heading = Heading {
    title: "ralph usage",
    subtitle: "test data",
};

fn est(usd: f64) -> Usd {
    Usd {
        known: Some(usd),
        estimate: true,
        ..Usd::default()
    }
}

fn group(key: &str, reported: Option<f64>, computed: Option<f64>) -> Group {
    Group {
        key: key.to_string(),
        metered: 1,
        reported: Usd {
            known: reported,
            ..Usd::default()
        },
        est: computed.map_or_else(Usd::default, est),
        ..Group::default()
    }
}

fn heights(svg: &str, fill: &str) -> Vec<f64> {
    svg.split("<rect")
        .filter(|rect| rect.contains(&format!("fill=\"{fill}\"")))
        .filter_map(|rect| {
            let tail = rect.split("height=\"").nth(1)?;
            tail.split('"').next()?.parse().ok()
        })
        .collect()
}

#[test]
fn days_without_usage_are_padded_to_zero() {
    let days = [
        group("2026-11-05", None, Some(1.0)),
        group("2026-11-08", None, Some(2.0)),
    ];
    let padded = pad_days(&days);
    let keys: Vec<_> = padded.iter().map(|day| day.key.as_str()).collect();
    assert_eq!(
        keys,
        ["2026-11-05", "2026-11-06", "2026-11-07", "2026-11-08"]
    );
    assert_eq!(padded[1].metered, 0);
    let svg = daily_svg(&days, &HEADING);
    assert!(svg.contains(">11-06<") && svg.contains(">11-07<"), "{svg}");
}

#[test]
fn the_daily_legend_names_the_est_series_and_colours_its_bars() {
    let days = [
        group("2026-11-05", Some(1.0), None),
        group("2026-11-06", None, Some(1.0)),
    ];
    let svg = daily_svg(&days, &HEADING);
    assert!(
        svg.contains(">est.<") && svg.contains(">reported<"),
        "{svg}"
    );
    assert_eq!(heights(&svg, REPORTED_FILL).len(), 1);
    assert_eq!(heights(&svg, EST_FILL).len(), 1);
}

#[test]
fn daily_bar_heights_scale_with_dollars() {
    let days = [
        group("2026-11-05", None, Some(1.0)),
        group("2026-11-06", None, Some(2.0)),
    ];
    let bars = heights(&daily_svg(&days, &HEADING), EST_FILL);
    assert_eq!(bars.len(), 2);
    assert!((bars[1] / bars[0] - 2.0).abs() < 1e-6, "{bars:?}");
}

#[test]
fn an_empty_daily_chart_says_so() {
    assert!(daily_svg(&[], &HEADING).contains(NO_USAGE));
}

#[test]
fn a_missing_model_keeps_its_label_in_the_bars() {
    let svg = bars_svg(&[group("(model missing)", Some(3.0), None)], &HEADING);
    assert!(svg.contains(">(model missing)<"), "{svg}");
}

#[test]
fn a_group_with_no_rows_reads_no_data_never_zero_dollars() {
    let cursor = Group {
        key: "cursor".to_string(),
        unmetered: 1,
        ..Group::default()
    };
    let svg = bars_svg(&[cursor], &HEADING);
    assert!(svg.contains(">cursor: no data<"), "{svg}");
    assert!(!svg.contains("$0"), "{svg}");
}

#[test]
fn an_all_codex_group_reads_excluded_never_a_price() {
    let codex = Group {
        key: "codex".to_string(),
        metered: 2,
        excluded: 2,
        ..Group::default()
    };
    let svg = bars_svg(&[codex], &HEADING);
    assert!(svg.contains(">codex: excluded<"), "{svg}");
    assert!(!svg.contains("$0") && !svg.contains("n/a"), "{svg}");
}

#[test]
fn bar_values_carry_est_only_for_computed_dollars() {
    let svg = bars_svg(
        &[group("a", None, Some(5.0)), group("b", Some(5.0), None)],
        &HEADING,
    );
    assert!(svg.contains(">$5.00 est. (50%)<"), "{svg}");
    assert!(svg.contains(">$5.00 (50%)<"), "{svg}");
}

#[test]
fn labels_are_xml_escaped() {
    let svg = bars_svg(&[group("<b>&\"", Some(1.0), None)], &HEADING);
    assert!(svg.contains("&lt;b&gt;&amp;&quot;"), "{svg}");
    assert!(!svg.contains("<b>"), "{svg}");
}

#[test]
fn an_unpriced_group_reads_its_line_never_zero_dollars() {
    let unpriced = Group {
        key: "(model missing)".to_string(),
        metered: 3,
        est: Usd {
            missing: true,
            estimate: true,
            ..Usd::default()
        },
        ..Group::default()
    };
    let svg = bars_svg(&[unpriced], &HEADING);
    assert!(svg.contains(">(model missing): no price<"), "{svg}");
    assert!(!svg.contains("$0"), "{svg}");
}

fn attr<'a>(element: &'a str, name: &str) -> &'a str {
    element
        .split(&format!("{name}=\""))
        .nth(1)
        .and_then(|tail| tail.split('"').next())
        .unwrap_or_default()
}

fn right_edges(svg: &str) -> Vec<f64> {
    svg.split("<text ")
        .skip(1)
        .filter_map(|element| {
            let x: f64 = attr(element, "x").parse().ok()?;
            let size: u8 = attr(element, "font-size").parse().ok()?;
            let content = element.split('>').nth(1)?.split('<').next()?;
            let width = text_width(content, size);
            Some(match attr(element, "text-anchor") {
                "end" => x,
                "middle" => x + width / 2.0,
                _ => x + width,
            })
        })
        .collect()
}

fn day(key: &str, reported: Option<f64>, computed: Option<f64>) -> Group {
    group(key, reported, computed)
}

#[test]
fn value_labels_stay_inside_the_svg_width() {
    let groups = [
        group("GUZ-1", Some(1000.0), Some(2000.0)),
        group("GUZ-2", Some(50.0), Some(25.0)),
    ];
    let svg = bars_svg(&groups, &HEADING);
    let widest = right_edges(&svg).into_iter().fold(0.0, f64::max);
    assert!(widest <= 900.0, "right edge {widest} in {svg}");
}

#[test]
fn a_mixed_bar_reads_reported_plus_est() {
    let svg = bars_svg(&[group("a", Some(40.0), Some(12.8))], &HEADING);
    assert!(svg.contains(">$40.00 + $12.80 est. (100%)<"), "{svg}");
}

#[test]
fn an_all_reported_bar_reads_plain_dollars() {
    let svg = bars_svg(&[group("a", Some(40.0), None)], &HEADING);
    assert!(svg.contains(">$40.00 (100%)<"), "{svg}");
    assert!(!svg.contains("est. ("), "{svg}");
}

#[test]
fn an_all_est_bar_reads_dollars_est() {
    let svg = bars_svg(&[group("a", None, Some(12.8))], &HEADING);
    assert!(svg.contains(">$12.80 est. (100%)<"), "{svg}");
}

#[test]
fn daily_value_labels_are_dollars() {
    let svg = daily_svg(&[day("2026-11-05", Some(3.2), None)], &HEADING);
    assert!(svg.contains(">$3.20<"), "{svg}");
}

#[test]
fn a_day_with_no_rows_has_no_label_and_no_bar() {
    let days = [
        day("2026-11-05", Some(2.3), None),
        day("2026-11-07", Some(2.3), None),
    ];
    let svg = daily_svg(&days, &HEADING);
    assert_eq!(svg.matches(">$2.30<").count(), 2, "{svg}");
    assert_eq!(heights(&svg, REPORTED_FILL).len(), 2, "{svg}");
}

#[test]
fn a_day_whose_rows_have_no_price_reads_no_price() {
    let unpriced = Group {
        key: "2026-11-05".to_string(),
        metered: 2,
        est: Usd {
            missing: true,
            estimate: true,
            ..Usd::default()
        },
        ..Group::default()
    };
    let svg = daily_svg(&[unpriced], &HEADING);
    assert!(svg.contains(">no price<"), "{svg}");
    assert!(heights(&svg, EST_FILL).is_empty(), "{svg}");
}

fn partial(key: &str, reported: Option<f64>, computed: Option<f64>) -> Group {
    let mut group = group(key, reported, computed);
    group.est.missing = true;
    group
}

#[test]
fn a_partly_priced_bar_reads_no_price_never_a_trailing_plus() {
    let svg = bars_svg(&[partial("a", None, Some(5.0))], &HEADING);
    assert!(svg.contains(">$5.00 est. + no price (100%)<"), "{svg}");
    let mixed = bars_svg(&[partial("a", Some(5.0), Some(5.0))], &HEADING);
    assert!(
        mixed.contains(">$5.00 + $5.00 est. + no price (100%)<"),
        "{mixed}"
    );
}

#[test]
fn a_partly_priced_day_is_starred_with_a_legend() {
    let svg = daily_svg(&[partial("2026-11-05", Some(3.2), None)], &HEADING);
    assert!(svg.contains(">$3.20*<"), "{svg}");
    assert!(svg.contains(">* = some rows have no price<"), "{svg}");
    assert!(!svg.contains("+ no price"), "{svg}");
}

#[test]
fn the_star_legend_shows_only_when_a_star_does() {
    let svg = daily_svg(&[day("2026-11-05", Some(3.2), None)], &HEADING);
    assert!(!svg.contains('*') && !svg.contains("some rows"), "{svg}");
}

fn axis_ticks(svg: &str) -> Vec<String> {
    svg.split("<text ")
        .skip(1)
        .filter(|element| attr(element, "x") == "62.0")
        .filter_map(|element| Some(element.split('>').nth(1)?.split('<').next()?.to_string()))
        .collect()
}

#[test]
fn axis_ticks_share_one_format_whole_dollars_from_a_one_dollar_step() {
    let svg = daily_svg(&[day("2026-11-05", Some(150.0), None)], &HEADING);
    let ticks = axis_ticks(&svg);
    assert!(ticks.len() > 2, "{svg}");
    assert!(ticks.iter().all(|tick| !tick.contains('.')), "{ticks:?}");
    assert_eq!(ticks.first().map(String::as_str), Some("$0"), "{ticks:?}");
}

#[test]
fn axis_ticks_keep_cents_below_a_one_dollar_step() {
    let svg = daily_svg(&[day("2026-11-05", Some(0.8), None)], &HEADING);
    let ticks = axis_ticks(&svg);
    assert!(ticks.len() > 2, "{svg}");
    assert!(ticks.iter().all(|tick| tick.contains('.')), "{ticks:?}");
}

#[test]
fn bar_values_all_carry_cents_and_thousands_separators() {
    let svg = bars_svg(
        &[
            group("a", None, Some(887.31)),
            group("b", Some(0.34), None),
            group("c", Some(1234.0), None),
        ],
        &HEADING,
    );
    assert!(svg.contains(">$887.31 est. ("), "{svg}");
    assert!(svg.contains(">$0.34 ("), "{svg}");
    assert!(svg.contains(">$1,234.00 ("), "{svg}");
}

#[test]
fn note_rows_sit_in_the_label_column_like_names() {
    let cursor = Group {
        key: "cursor".to_string(),
        unmetered: 1,
        ..Group::default()
    };
    let svg = bars_svg(&[group("claude", Some(3.0), None), cursor], &HEADING);
    let element = |content: &str| {
        svg.split("<text ")
            .find(|element| element.contains(&format!(">{content}<")))
            .unwrap_or_default()
            .to_string()
    };
    let name = element("claude");
    let note = element("cursor: no data");
    assert_eq!(attr(&note, "x"), "220.0", "{svg}");
    assert_eq!(attr(&note, "text-anchor"), "end", "{svg}");
    assert_eq!(attr(&name, "x"), attr(&note, "x"), "{svg}");
}

#[test]
fn daily_labels_all_carry_cents_and_thousands_separators() {
    let days = [
        day("2026-11-05", Some(145.0), None),
        day("2026-11-06", Some(0.14), None),
        day("2026-11-07", Some(1234.0), None),
        partial("2026-11-08", Some(87.26), None),
    ];
    let svg = daily_svg(&days, &HEADING);
    for label in [">$145.00<", ">$0.14<", ">$1,234.00<", ">$87.26*<"] {
        assert!(svg.contains(label), "{label} in {svg}");
    }
}

fn text_y(svg: &str, content: &str) -> f64 {
    svg.split("<text ")
        .find(|element| element.contains(&format!(">{content}<")))
        .map(|element| attr(element, "y").parse().unwrap_or(0.0))
        .unwrap_or(0.0)
}

#[test]
fn x_labels_stack_the_weekday_over_the_date_below_the_axis() {
    let svg = daily_svg(&[day("2026-11-05", Some(3.2), None)], &HEADING);
    let weekday = text_y(&svg, "Thu");
    let date = text_y(&svg, "11-05");
    let axis = text_y(&svg, "$0.00") + 4.0;
    assert!(weekday > axis && date > weekday, "{axis} {weekday} {date}");
    assert!(date < 420.0, "{date}");
}

#[test]
fn every_labelled_day_names_its_weekday() {
    let days = [
        day("2026-11-08", Some(1.0), None),
        day("2026-11-09", Some(1.0), None),
    ];
    let svg = daily_svg(&days, &HEADING);
    assert!(svg.contains(">Sun<") && svg.contains(">Mon<"), "{svg}");
}

#[test]
fn a_bar_with_an_excluded_part_says_so_after_its_dollars() {
    let merged = Group {
        metered: 3,
        excluded: 2,
        ..group("gpt-6.1-sol", None, Some(4.0))
    };
    let svg = bars_svg(&[merged], &HEADING);
    assert!(svg.contains(">$4.00 est. + excluded (100%)<"), "{svg}");
}

#[test]
fn an_unpriced_part_comes_before_the_excluded_part_in_a_bar_label() {
    let mut est = est(4.0);
    est.missing = true;
    let merged = Group {
        metered: 3,
        excluded: 2,
        est,
        ..group("m", None, None)
    };
    let svg = bars_svg(&[merged], &HEADING);
    assert!(
        svg.contains(">$4.00 est. + no price + excluded (100%)<"),
        "{svg}"
    );
}

#[test]
fn a_bar_with_no_excluded_part_keeps_its_label() {
    let svg = bars_svg(&[group("a", None, Some(4.0))], &HEADING);
    assert!(svg.contains(">$4.00 est. (100%)<"), "{svg}");
    assert!(!svg.contains("excluded"), "{svg}");
}
