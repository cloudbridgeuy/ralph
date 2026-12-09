use ralph_core::stream::blocks::{FindToolsFound, FoundTool, MAX_FIND_TOOLS_ROWS};
use ralph_core::workers_view::cut;
use unicode_width::UnicodeWidthStr;

use crate::render::tool_renderers::context::{ansi, RenderContext};

const HEAD: &str = "  ";
const INDENT: &str = "    ";
const GAP: &str = "  ";

pub fn render_find_tools_result(ctx: &RenderContext, found: &FindToolsFound) -> String {
    match found {
        FindToolsFound::Tools { tools, fallback } => {
            let mut out = tools_lines(ctx, tools);
            out.extend(
                fallback
                    .iter()
                    .map(|detail| dim(ctx, &cut(&format!("{HEAD}{detail}"), ctx.width)) + "\n"),
            );
            out.concat()
        }
        FindToolsFound::Domains(names) => {
            let head = dim(ctx, &format!("{HEAD}{}", counted(names.len(), "domain"))) + "\n";
            let line = cut(&format!("{INDENT}{}", names.join(", ")), ctx.width);
            format!("{head}{line}\n")
        }
    }
}

fn tools_lines(ctx: &RenderContext, tools: &[FoundTool]) -> Vec<String> {
    if tools.is_empty() {
        return vec![dim(ctx, &format!("{HEAD}no tools")) + "\n"];
    }
    let shown = &tools[..tools.len().min(MAX_FIND_TOOLS_ROWS)];
    let name_width = shown
        .iter()
        .map(|tool| tool.name.width())
        .max()
        .unwrap_or(0);
    let scores: Vec<Option<String>> = shown
        .iter()
        .map(|tool| tool.score.map(|score| format!("{score:.2}")))
        .collect();
    let score_width = scores.iter().flatten().map(|score| score.width()).max();
    let mut lines = vec![dim(ctx, &format!("{HEAD}{}", counted(tools.len(), "tool"))) + "\n"];
    for (tool, score) in shown.iter().zip(&scores) {
        let name = format!("{:<name_width$}", tool.name);
        let score =
            score_width.map(|size| format!("{:<size$}", score.as_deref().unwrap_or_default()));
        let used = INDENT.width()
            + name.width()
            + score
                .as_deref()
                .map_or(0, |score| GAP.width() + score.width());
        let summary = cut(&tool.summary, ctx.width.saturating_sub(used + GAP.width()));
        let summary = if summary.is_empty() {
            String::new()
        } else {
            format!("{GAP}{summary}")
        };
        lines.push(format!(
            "{INDENT}{}{}{summary}\n",
            paint(ctx, ctx.tools.label_fg(), &name),
            score.map_or(String::new(), |score| format!("{GAP}{}", dim(ctx, &score))),
        ));
    }
    if tools.len() > shown.len() {
        let hidden = format!("{INDENT}… {} more", tools.len() - shown.len());
        lines.push(dim(ctx, &hidden) + "\n");
    }
    lines
}

fn counted(count: usize, noun: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{plural}")
}

fn dim(ctx: &RenderContext, text: &str) -> String {
    paint(ctx, ansi::DIM.to_string(), text)
}

fn paint(ctx: &RenderContext, style: String, text: &str) -> String {
    match ctx.terminal {
        true => format!("{style}{text}{}", ansi::RESET),
        false => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use ralph_core::stream::blocks::FoundTool;

    use super::*;
    use crate::highlight::Highlighter;

    fn tool(name: &str, score: Option<f64>, summary: &str) -> FoundTool {
        FoundTool {
            name: name.to_string(),
            score,
            summary: summary.to_string(),
        }
    }

    fn tools(tools: Vec<FoundTool>, fallback: Option<&str>) -> FindToolsFound {
        FindToolsFound::Tools {
            tools,
            fallback: fallback.map(str::to_string),
        }
    }

    fn plain(found: &FindToolsFound) -> String {
        let highlighter = Highlighter::new();
        render_find_tools_result(&RenderContext::plain(&highlighter), found)
    }

    #[test]
    fn ranked_rows_print_the_count_then_name_score_and_summary() {
        let found = tools(
            vec![
                tool("linear_issue_get", Some(1.0), "Get a Linear issue."),
                tool("linear_issue_list", Some(0.41), "List Linear issues"),
            ],
            None,
        );
        assert_eq!(
            plain(&found),
            "  2 tools\n    linear_issue_get   1.00  Get a Linear issue.\n    linear_issue_list  0.41  List Linear issues\n"
        );
    }

    #[test]
    fn more_tools_than_the_cap_print_a_hidden_count() {
        let found = tools(
            (0..7)
                .map(|n| tool(&format!("tool_{n}"), None, "Does a thing"))
                .collect(),
            None,
        );
        let out = plain(&found);
        assert_eq!(out.lines().count(), 7, "{out}");
        assert!(out.starts_with("  7 tools\n"), "{out}");
        assert!(out.ends_with("    … 2 more\n"), "{out}");
    }

    #[test]
    fn rows_are_cut_to_the_terminal_width() {
        let found = tools(vec![tool("tool_a", Some(0.5), &"w".repeat(300))], None);
        let out = plain(&found);
        assert!(out.lines().count() > 1, "{out}");
        assert!(out.lines().all(|line| line.chars().count() <= 80), "{out}");
    }

    #[test]
    fn plain_output_has_no_ansi_and_terminal_output_dims_the_score() {
        let found = tools(vec![tool("tool_a", Some(0.5), "Does a thing")], None);
        assert!(!plain(&found).contains('\x1b'));
        let highlighter = Highlighter::new();
        let colored = render_find_tools_result(&RenderContext::terminal(&highlighter), &found);
        assert!(colored.contains("\x1b[2m0.50"), "{colored:?}");
    }

    #[test]
    fn fallback_detail_prints_as_one_line_after_the_rows() {
        let found = tools(
            vec![tool("tool_a", Some(0.5), "Does a thing")],
            Some("used local ranker"),
        );
        assert!(plain(&found).ends_with("  used local ranker\n"));
    }

    #[test]
    fn domains_print_a_count_and_one_joined_line() {
        let found = FindToolsFound::Domains(vec!["linear".to_string(), "slack".to_string()]);
        assert_eq!(plain(&found), "  2 domains\n    linear, slack\n");
    }

    #[test]
    fn no_tools_print_no_tools() {
        assert_eq!(plain(&tools(Vec::new(), None)), "  no tools\n");
    }
}
