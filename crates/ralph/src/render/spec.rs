use ralph_core::ansi::{BOLD, CYAN, DIM, GREEN, RED, RESET, YELLOW};
use ralph_core::spec::{
    parse_and_resolve, Justify, ProgressBarProps, ResolvedComponent, ResolvedNode, SparkProps,
    SpecLimits, SpecTone, TableProps,
};
use ralph_core::table_fit::{table_layout, Layout};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::RenderContext;
use crate::frame::display_width;

const SPARK_BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

pub(crate) fn render_spec_block(ctx: &RenderContext<'_>, content: &str) -> Option<String> {
    if ctx.width < 8 {
        return None;
    }
    let root = parse_and_resolve(content, &SpecLimits::default()).ok()?;
    let lines = render_node(&root, ctx.width);
    let mut out = lines.join("\n");
    out.push('\n');
    Some(out)
}

fn tone_code(tone: SpecTone) -> &'static str {
    match tone {
        SpecTone::Ok => GREEN,
        SpecTone::Bad => RED,
        SpecTone::Warn => YELLOW,
        SpecTone::Info | SpecTone::Accent => CYAN,
        SpecTone::Neutral => DIM,
    }
}

fn render_node(node: &ResolvedNode, width: usize) -> Vec<String> {
    match &node.component {
        ResolvedComponent::Card(card) => {
            let inner_w = width.saturating_sub(4);
            let rule = "─".repeat(inner_w + 2);
            let mut out = vec![format!("{DIM}╭{rule}╮{RESET}")];
            let title_tone = card.tone.map_or("", tone_code);
            let title = format!("{title_tone}{BOLD}{}{RESET}", card.title);
            let header = match card.subtitle.as_deref().filter(|s| !s.is_empty()) {
                Some(sub) => {
                    let sub_styled = format!("{DIM}{sub}{RESET}");
                    let gap = inner_w.saturating_sub(display_width(&title) + sub.width());
                    if gap >= 2 {
                        format!("{title}{}{sub_styled}", " ".repeat(gap))
                    } else {
                        title
                    }
                }
                None => title,
            };
            out.push(box_line(&header, inner_w));
            out.push(format!("{DIM}├{rule}┤{RESET}"));
            for child in &node.children {
                for line in render_node(child, inner_w) {
                    out.push(box_line(&line, inner_w));
                }
            }
            out.push(format!("{DIM}╰{rule}╯{RESET}"));
            out
        }
        ResolvedComponent::Stack(_) => node
            .children
            .iter()
            .flat_map(|child| render_node(child, width))
            .collect(),
        ResolvedComponent::Row(row) => render_row(&node.children, row.justify, width),
        ResolvedComponent::KeyValue(_) | ResolvedComponent::Pill(_) => {
            vec![clamp_ansi(&render_inline(node), width)]
        }
        ResolvedComponent::Table(t) => render_table(t, width),
        ResolvedComponent::ProgressBar(p) => render_progress(p, width),
        ResolvedComponent::Spark(s) => vec![clamp_ansi(&render_spark(s), width)],
        ResolvedComponent::Callout(c) => {
            let tone = tone_code(c.tone);
            let mut out = vec![clamp_ansi(
                &format!("{tone}┃ {BOLD}{}{RESET}", c.title),
                width,
            )];
            for line in wrap_plain(&c.body, width.saturating_sub(2).max(1)) {
                out.push(clamp_ansi(&format!("{tone}┃{RESET} {line}"), width));
            }
            out
        }
        ResolvedComponent::Prose(p) => {
            let prefix = if p.muted { DIM } else { "" };
            let suffix = if p.muted { RESET } else { "" };
            wrap_plain(&p.text, width.max(1))
                .into_iter()
                .map(|line| clamp_ansi(&format!("{prefix}{line}{suffix}"), width))
                .collect()
        }
    }
}

fn is_inline(node: &ResolvedNode) -> bool {
    matches!(
        node.component,
        ResolvedComponent::KeyValue(_) | ResolvedComponent::Pill(_)
    )
}

fn render_inline(node: &ResolvedNode) -> String {
    match &node.component {
        ResolvedComponent::KeyValue(kv) => {
            let tone = kv.tone.map_or("", tone_code);
            format!("{DIM}{}:{RESET} {tone}{BOLD}{}{RESET}", kv.label, kv.value)
        }
        ResolvedComponent::Pill(p) => format!("{}[{}]{RESET}", tone_code(p.tone), p.label),
        _ => String::new(),
    }
}

fn render_row(children: &[ResolvedNode], justify: Option<Justify>, width: usize) -> Vec<String> {
    if children.is_empty() {
        return Vec::new();
    }
    if !children.iter().all(is_inline) {
        return children
            .iter()
            .flat_map(|c| render_node(c, width))
            .collect();
    }
    let items: Vec<String> = children.iter().map(render_inline).collect();
    let total: usize =
        items.iter().map(|s| display_width(s)).sum::<usize>() + items.len().saturating_sub(1) * 2;
    if total <= width && justify == Some(Justify::Between) && items.len() > 1 {
        let spare = width - items.iter().map(|s| display_width(s)).sum::<usize>();
        let gaps = items.len() - 1;
        let base = spare / gaps;
        let extra = spare % gaps;
        let mut line = String::new();
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                line.push_str(&" ".repeat(base + usize::from(i <= extra)));
            }
            line.push_str(item);
        }
        return vec![clamp_ansi(&line, width)];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut used = 0;
    for item in items {
        let w = display_width(&item);
        if used > 0 && used + 2 + w > width {
            lines.push(clamp_ansi(&current, width));
            current.clear();
            used = 0;
        }
        if used > 0 {
            current.push_str("  ");
            used += 2;
        }
        current.push_str(&item);
        used += w;
    }
    if !current.is_empty() {
        lines.push(clamp_ansi(&current, width));
    }
    lines
}

fn render_table(table: &TableProps, width: usize) -> Vec<String> {
    if table.columns.is_empty() {
        return Vec::new();
    }
    let mut natural: Vec<usize> = table.columns.iter().map(|c| c.width()).collect();
    for row in &table.rows {
        for (i, cell) in row.iter().enumerate() {
            if let Some(slot) = natural.get_mut(i) {
                *slot = (*slot).max(cell.text().width());
            }
        }
    }
    match table_layout(&natural, width) {
        Layout::Grid(widths) => render_grid(table, &widths, width),
        Layout::Records => render_records(table, width),
    }
}

fn render_grid(table: &TableProps, widths: &[usize], max_w: usize) -> Vec<String> {
    let head = table
        .columns
        .iter()
        .zip(widths)
        .enumerate()
        .map(|(i, (col, &w))| {
            let cell = pad_plain(col, w, table.align_right.contains(&i));
            format!("{DIM}{BOLD}{cell}{RESET}")
        })
        .collect::<Vec<_>>()
        .join(" ");
    let rule_w = widths
        .iter()
        .sum::<usize>()
        .saturating_add(widths.len().saturating_sub(1))
        .min(max_w);
    let mut out = vec![
        clamp_ansi(&head, max_w),
        format!("{DIM}{}{RESET}", "─".repeat(rule_w)),
    ];
    for row in &table.rows {
        let line = widths
            .iter()
            .enumerate()
            .map(|(i, &w)| {
                let (text, tone) = row.get(i).map_or(("", None), |c| (c.text(), c.tone()));
                let padded = pad_plain(text, w, table.align_right.contains(&i));
                tone.map_or(padded.clone(), |t| {
                    format!("{}{padded}{RESET}", tone_code(t))
                })
            })
            .collect::<Vec<_>>()
            .join(" ");
        out.push(clamp_ansi(&line, max_w));
    }
    out
}

fn render_records(table: &TableProps, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    for (idx, row) in table.rows.iter().enumerate() {
        if idx > 0 {
            out.push(format!("{DIM}{}{RESET}", "─".repeat(width.min(24))));
        }
        for (col_i, cell) in row.iter().enumerate() {
            let label = table.columns.get(col_i).map_or("", String::as_str);
            let value = cell.tone().map_or_else(
                || cell.text().to_string(),
                |t| format!("{}{}{RESET}", tone_code(t), cell.text()),
            );
            out.push(clamp_ansi(&format!("{DIM}{label}:{RESET} {value}"), width));
        }
    }
    out
}

fn render_progress(p: &ProgressBarProps, width: usize) -> Vec<String> {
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
    let tone = p.tone.map_or(CYAN, tone_code);
    let bar_w = width.clamp(8, 24);
    let filled = (((val / max) * bar_w as f64).round() as usize).min(bar_w);
    let bar = format!(
        "{tone}{}{DIM}{}{RESET}",
        "█".repeat(filled),
        "░".repeat(bar_w - filled)
    );
    let tail = p
        .detail
        .as_deref()
        .filter(|d| !d.is_empty())
        .map_or_else(String::new, |d| format!("  {tone}{d}{RESET}"));
    let one_line = format!("{}  {bar}{tail}", p.label);
    if display_width(&one_line) <= width {
        vec![one_line]
    } else {
        vec![
            clamp_ansi(&format!("{}{tail}", p.label), width),
            clamp_ansi(&bar, width),
        ]
    }
}

fn render_spark(s: &SparkProps) -> String {
    let vals: Vec<f64> = s.values.iter().copied().filter(|v| v.is_finite()).collect();
    let Some((min, max)) = vals
        .iter()
        .copied()
        .reduce(f64::min)
        .zip(vals.iter().copied().reduce(f64::max))
    else {
        return format!("{DIM}{}: —{RESET}", s.label);
    };
    let span = max - min;
    let bars: String = vals
        .iter()
        .map(|&v| {
            let norm = if span > 0.0 { (v - min) / span } else { 0.5 };
            SPARK_BARS[(norm * 7.0).round().clamp(0.0, 7.0) as usize]
        })
        .collect();
    let unit = s.unit.as_deref().unwrap_or("");
    let last = vals.last().copied().unwrap_or(0.0);
    let tone = s.tone.map_or(CYAN, tone_code);
    format!(
        "{DIM}{}:{RESET} {tone}{bars}{RESET}  {DIM}last {last}{unit}, max {max}{unit}{RESET}",
        s.label
    )
}

fn box_line(line: &str, inner_w: usize) -> String {
    let clamped = clamp_ansi(line, inner_w);
    let pad = " ".repeat(inner_w.saturating_sub(display_width(&clamped)));
    format!("{DIM}│{RESET} {clamped}{pad} {DIM}│{RESET}")
}

fn pad_plain(text: &str, width: usize, right: bool) -> String {
    let truncated = truncate_plain(text, width);
    let pad = " ".repeat(width.saturating_sub(truncated.width()));
    if right {
        format!("{pad}{truncated}")
    } else {
        format!("{truncated}{pad}")
    }
}

fn truncate_plain(text: &str, max_w: usize) -> String {
    if text.width() <= max_w || max_w == 0 {
        return if max_w == 0 {
            String::new()
        } else {
            text.to_string()
        };
    }
    let (mut out, mut used) = (String::new(), 0);
    for ch in text.chars() {
        let w = ch.width().unwrap_or(0);
        if used + w + 1 > max_w {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

fn clamp_ansi(line: &str, max_w: usize) -> String {
    if display_width(line) <= max_w || max_w == 0 {
        return if max_w == 0 {
            String::new()
        } else {
            line.to_string()
        };
    }
    let (mut out, mut used, mut esc) = (String::new(), 0, false);
    for ch in line.chars() {
        if esc || ch == '\x1b' {
            esc = ch == '\x1b' || !ch.is_ascii_alphabetic();
            out.push(ch);
            continue;
        }
        let w = ch.width().unwrap_or(0);
        if used + w + 1 > max_w {
            out.push('…');
            out.push_str(RESET);
            return out;
        }
        out.push(ch);
        used += w;
    }
    out
}

fn wrap_plain(text: &str, max_w: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut line = String::new();
    let mut used = 0;
    for word in text.split_whitespace() {
        let w = word.width();
        if used > 0 && used + 1 + w > max_w {
            out.push(std::mem::take(&mut line));
            used = 0;
        }
        if used > 0 {
            line.push(' ');
            used += 1;
        }
        line.push_str(word);
        used += w;
    }
    if !line.is_empty() || out.is_empty() {
        out.push(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::frame::strip_ansi;
    use crate::highlight::{Highlighter, ThemeConfig};
    use crate::render::text::render_code_block;
    use crate::render::{RenderContext, Viewport};
    use unicode_width::UnicodeWidthStr;

    #[test]
    fn wide_table_clamps_within_terminal_columns() {
        let highlighter = Highlighter::with_config(ThemeConfig::default()).unwrap();
        let spec = concat!(
            r#"{"op":"add","path":"/root","value":"card"}"#,
            "\n",
            r#"{"op":"add","path":"/elements/card","value":{"type":"Card","props":{"title":"Epic · 6-Col Wide Table","subtitle":"clamp test","tone":"accent"},"children":["tbl"]}}"#,
            "\n",
            r#"{"op":"add","path":"/elements/tbl","value":{"type":"Table","props":{"columns":["Ticket","Title","Lane","State","Blocker","Git / CI"],"rows":[["RAL-401","Flat Spec + RFC 6902 patcher implementation","core",{"text":"Done","tone":"ok"},"—",{"text":"pushed · CI ok","tone":"ok"}],["RAL-404","POST /api/render spec + 413 cap","web",{"text":"Blocked","tone":"bad"},"RAL-403",{"text":"+1 unpushed · CI red","tone":"bad"}]]},"children":[]}}"#,
        );
        for cols in [72u16, 92u16] {
            let mut ctx =
                RenderContext::terminal(&highlighter).with_viewport(Viewport::fixed(cols, 24));
            ctx.images = None;
            let out = render_code_block(&ctx, spec, Some("spec"));
            let plain = strip_ansi(&out);
            assert!(
                plain.contains('╭') && plain.contains('╰'),
                "expected rendered card at {cols} cols:\n{plain}"
            );
            for line in plain.lines() {
                assert!(
                    line.width() <= usize::from(cols),
                    "line exceeded {cols} cols (got {}): {line:?}",
                    line.width()
                );
            }
        }
        let mut ctx = RenderContext::terminal(&highlighter).with_viewport(Viewport::fixed(80, 24));
        ctx.images = None;
        let bad = render_code_block(&ctx, "{not valid spec", Some("spec"));
        assert!(strip_ansi(&bad).starts_with("── spec "));
    }
}
