use ralph_core::spec::{
    parse_and_resolve, Justify, ProgressBarProps, ResolvedComponent, ResolvedNode, SpecError,
    SpecLimits, SpecTone, TableProps,
};

use crate::render::{
    empty, escape, frame, kv_inline, pill, render_markdown, spark_bars_svg, table, PillShape,
    Shape, Tone,
};

fn map_tone(tone: SpecTone) -> Tone {
    match tone {
        SpecTone::Ok => Tone::Ok,
        SpecTone::Bad => Tone::Bad,
        SpecTone::Warn => Tone::Warn,
        SpecTone::Info => Tone::Info,
        SpecTone::Accent => Tone::Accent,
        SpecTone::Neutral => Tone::Neutral,
    }
}

fn tone_attr(tone: Option<SpecTone>) -> String {
    tone.map_or_else(String::new, |t| {
        format!(" data-tone=\"{}\"", map_tone(t).as_str())
    })
}

pub fn render_spec_html(input: &str) -> Result<String, SpecError> {
    let root = parse_and_resolve(input, &SpecLimits::default())?;
    Ok(render_node(&root))
}

fn render_children(children: &[ResolvedNode]) -> String {
    children.iter().map(render_node).collect()
}

fn render_node(node: &ResolvedNode) -> String {
    let kids = render_children(&node.children);
    match &node.component {
        ResolvedComponent::Card(c) => {
            let aside = c.subtitle.as_deref().map(escape);
            let boxed = frame(Shape::Round, Some(&c.title), &kids, aside.as_deref());
            format!("<div class=\"spec-card\"{}>{boxed}</div>", tone_attr(c.tone))
        }
        ResolvedComponent::Stack(_) => format!("<div class=\"spec-stack\">{kids}</div>"),
        ResolvedComponent::Row(r) => {
            let justify = match r.justify.unwrap_or_default() {
                Justify::Start => "start",
                Justify::Between => "between",
                Justify::End => "end",
            };
            format!("<div class=\"spec-row\" data-justify=\"{justify}\">{kids}</div>")
        }
        ResolvedComponent::KeyValue(item) => {
            let inner = kv_inline(&[(&item.label, &item.value)]);
            format!("<div class=\"spec-kv\"{}>{inner}</div>", tone_attr(item.tone))
        }
        ResolvedComponent::Pill(p) => pill(map_tone(p.tone), PillShape::Round, None, &p.label),
        ResolvedComponent::Table(t) => render_table(t),
        ResolvedComponent::ProgressBar(p) => render_progress(p),
        ResolvedComponent::Spark(s) => {
            let chart = spark_bars_svg(&s.values, 120.0, 20.0, &s.label)
                .unwrap_or_else(|| empty("No data"));
            let unit = s
                .unit
                .as_deref()
                .map(|u| format!("<span class=\"spec-muted\">{}</span>", escape(u)))
                .unwrap_or_default();
            format!(
                "<div class=\"spec-spark\"{}><span>{}</span>{chart}{unit}</div>",
                tone_attr(s.tone),
                escape(&s.label)
            )
        }
        ResolvedComponent::Callout(c) => format!(
            "<div class=\"spec-callout\" data-tone=\"{}\"><div class=\"spec-callout-title\">{}</div><p>{}</p></div>",
            map_tone(c.tone).as_str(),
            escape(&c.title),
            escape(&c.body)
        ),
        ResolvedComponent::Prose(p) => {
            let html = render_markdown(&p.text);
            if p.muted {
                format!("<div class=\"spec-muted\">{html}</div>")
            } else {
                html
            }
        }
    }
}

fn render_table(t: &TableProps) -> String {
    let has_tones = t
        .rows
        .iter()
        .any(|row| row.iter().any(|cell| cell.tone().is_some()));
    if !has_tones && t.align_right.is_empty() {
        let headers: Vec<&str> = t.columns.iter().map(String::as_str).collect();
        let rows: Vec<Vec<&str>> = t
            .rows
            .iter()
            .map(|r| r.iter().map(|c| c.text()).collect())
            .collect();
        return table(&headers, &rows);
    }
    let head: String = t
        .columns
        .iter()
        .enumerate()
        .map(|(i, col)| {
            let class = if t.align_right.contains(&i) {
                " class=\"num\""
            } else {
                ""
            };
            format!("<th scope=\"col\"{class}>{}</th>", escape(col))
        })
        .collect();
    let body: String = t
        .rows
        .iter()
        .map(|row| {
            let cells: String = (0..t.columns.len().max(row.len()))
                .map(|i| {
                    let class = if t.align_right.contains(&i) {
                        " class=\"num\""
                    } else {
                        ""
                    };
                    let inner = match row.get(i) {
                        Some(cell) => match cell.tone() {
                            Some(tone) => format!(
                                "<span class=\"spec-tone\" data-tone=\"{}\">{}</span>",
                                map_tone(tone).as_str(),
                                escape(cell.text())
                            ),
                            None => escape(cell.text()),
                        },
                        None => String::new(),
                    };
                    format!("<td{class}>{inner}</td>")
                })
                .collect();
            format!("<tr>{cells}</tr>")
        })
        .collect();
    format!("<r-table><table><thead><tr>{head}</tr></thead><tbody>{body}</tbody></table></r-table>")
}

fn render_progress(p: &ProgressBarProps) -> String {
    let max = if p.max.is_finite() && p.max > 0.0 {
        p.max
    } else {
        100.0
    };
    let val = if p.value.is_finite() {
        p.value.clamp(0.0, max)
    } else {
        0.0
    };
    let detail = p
        .detail
        .as_deref()
        .map(|d| format!("<span class=\"spec-muted\">{}</span>", escape(d)))
        .unwrap_or_default();
    format!(
        "<div class=\"spec-progress\"{}><div class=\"spec-progress-head\"><span>{}</span>{detail}</div><progress value=\"{val}\" max=\"{max}\"></progress></div>",
        tone_attr(p.tone),
        escape(&p.label)
    )
}
