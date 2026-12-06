use super::wrap::render_prose;
use crate::highlight::{Highlighter, ThemeConfig};
use crate::markdown::{markdown_skin, MarkdownTheme, Palette};
use crate::render::{render_markdown, RenderContext, Viewport};
use unicode_width::UnicodeWidthStr;

const PLAN: &str = "\
| # | Commit | Files | Tests | Risk | Size |
|---|---|---|---|---|---|
| 1 | red tests for vertical records | crates/core/src/markdown_table.rs | table_flips_to_records_below_width | low | ~80 |
| 2 | render records when the table does not fit | crates/ralph/src/render/wrap.rs | narrow_pane_shows_header_value_lines | medium, touches every answer | ~150 |
";

const WORDS: [&str; 12] = [
    "alpha", "beta", "gamma", "delta", "epsilon", "zeta", "theta", "iota", "kappa", "lambda",
    "omicron", "sigma",
];

fn prose_table() -> String {
    let notes = |shift: usize| -> String {
        (0..30)
            .map(|i| WORDS[(i + shift) % WORDS.len()])
            .collect::<Vec<_>>()
            .join(" ")
    };
    format!(
        "| Step | Owner | Notes |\n|---|---|---|\n| one | planner | {} |\n| two | builder | {} |\n",
        notes(0),
        notes(5)
    )
}

fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match (ch, chars.peek()) {
            ('\x1b', Some(']')) => {
                while let Some(ch) = chars.next() {
                    if ch == '\x07' || (ch == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            ('\x1b', _) => {
                chars.by_ref().find(|ch| ch.is_ascii_alphabetic());
            }
            _ => out.push(ch),
        }
    }
    out
}

fn lines_at(src: &str, width: usize) -> Vec<String> {
    let skin = markdown_skin(&Palette::default());
    plain(&render_prose(&skin, src, width))
        .lines()
        .map(|line| line.trim_end().to_string())
        .collect()
}

fn markdown_at(src: &str, cols: u16) -> Vec<String> {
    let highlighter = Highlighter::with_config(ThemeConfig::default()).unwrap();
    let ctx = RenderContext::terminal(&highlighter).with_viewport(Viewport::fixed(cols, 40));
    plain(&render_markdown(&ctx, src, &MarkdownTheme::default()))
        .lines()
        .map(|line| line.trim_end().to_string())
        .collect()
}

fn is_grid(lines: &[String]) -> bool {
    lines.iter().any(|line| line.contains('│'))
}

fn count_starting(lines: &[String], prefix: &str) -> usize {
    lines.iter().filter(|line| line.starts_with(prefix)).count()
}

#[test]
fn a_six_column_table_at_40_columns_renders_one_block_per_row() {
    let lines = lines_at(PLAN, 40);
    assert!(!is_grid(&lines), "{lines:#?}");
    assert_eq!(count_starting(&lines, "• #: "), 2, "{lines:#?}");
    assert!(lines.contains(&"• Size: ~150".to_string()), "{lines:#?}");
    assert!(lines.contains(&"• Risk: low".to_string()), "{lines:#?}");
}

#[test]
fn a_wide_but_wrappable_prose_table_at_120_columns_stays_a_grid() {
    let lines = lines_at(&prose_table(), 120);
    assert!(is_grid(&lines), "{lines:#?}");
    assert!(
        lines.iter().any(|line| line.contains("planner")),
        "{lines:#?}"
    );
    assert!(lines.iter().all(|line| line.width() <= 120), "{lines:#?}");
}

#[test]
fn record_lines_never_exceed_the_render_width() {
    for width in [20, 40, 80] {
        for line in lines_at(PLAN, width) {
            assert!(line.width() <= width, "{width} columns: {line}");
        }
    }
}

#[test]
fn long_values_wrap_indented_under_their_field() {
    let lines = lines_at(PLAN, 40);
    let at = lines
        .iter()
        .position(|line| line.starts_with("• Commit: render records"))
        .unwrap_or_else(|| panic!("{lines:#?}"));
    let next = &lines[at + 1];
    assert!(
        next.starts_with("  ") && next.contains("not fit"),
        "{lines:#?}"
    );
}

#[test]
fn empty_cells_drop_their_field_line_and_an_empty_row_keeps_a_bullet() {
    let src = "\
| Name | Notes | Extra | More |
|---|---|---|---|
| alpha | | one two three four five six seven | eight nine ten eleven twelve thirteen |
| | | | |
";
    let lines = lines_at(src, 40);
    assert!(!is_grid(&lines), "{lines:#?}");
    assert_eq!(count_starting(&lines, "• Notes"), 0, "{lines:#?}");
    assert_eq!(count_starting(&lines, "• Name: alpha"), 1, "{lines:#?}");
    assert_eq!(
        lines.iter().filter(|line| *line == "•").count(),
        1,
        "{lines:#?}"
    );
}

#[test]
fn cell_width_is_display_width_for_emoji_cjk_and_styled_cells() {
    let src = "| 名前 | **State** |\n|---|---|\n| 日本語の表 | 🚀🚀 ok |\n";
    let lines = lines_at(src, 20);
    assert!(is_grid(&lines), "{lines:#?}");
    assert!(
        lines.iter().any(|line| line.contains("日本語の表")),
        "{lines:#?}"
    );
    assert!(
        lines.iter().any(|line| line.contains("🚀🚀 ok")),
        "{lines:#?}"
    );
    assert!(lines.iter().all(|line| line.width() <= 20), "{lines:#?}");
}

#[test]
fn a_header_with_inline_code_or_a_link_renders_in_both_layouts() {
    let src = "\
| `id` | [docs](https://example.com) | Notes |
|---|---|---|
| r1 | yes | one two three four five six seven eight nine ten eleven twelve |
";
    let wide = markdown_at(src, 120);
    assert!(is_grid(&wide), "{wide:#?}");
    assert!(
        wide.iter()
            .any(|line| line.contains("id") && line.contains("docs")),
        "{wide:#?}"
    );
    let narrow = markdown_at(src, 30);
    assert!(!is_grid(&narrow), "{narrow:#?}");
    assert_eq!(count_starting(&narrow, "• id: r1"), 1, "{narrow:#?}");
    let docs = narrow
        .iter()
        .position(|line| line.starts_with("• docs"))
        .unwrap_or_else(|| panic!("{narrow:#?}"));
    let joined = format!("{} {}", narrow[docs], narrow[docs + 1].trim());
    assert!(joined.contains(": yes"), "{narrow:#?}");
}

#[test]
fn a_grid_table_after_a_records_table_stays_a_grid() {
    let src = format!("{PLAN}\nbetween\n\n| a | b |\n|---|---|\n| x | y |\n");
    let lines = lines_at(&src, 40);
    assert_eq!(count_starting(&lines, "• #: "), 2, "{lines:#?}");
    assert!(
        lines.iter().any(|line| line.starts_with("│x")),
        "{lines:#?}"
    );
}

#[test]
fn grid_cells_wrap_at_word_boundaries() {
    let lines = lines_at(&prose_table(), 120);
    let known = ["Step", "Owner", "Notes", "one", "two", "planner", "builder"];
    for line in lines.iter().filter(|line| line.contains('│')) {
        for word in line
            .split(['│', '├', '┼', '┤', '─'])
            .flat_map(str::split_whitespace)
        {
            assert!(
                WORDS.contains(&word) || known.contains(&word),
                "{word:?} cut in {line}"
            );
        }
    }
}

#[test]
fn rerendering_at_a_new_width_flips_the_layout() {
    assert!(is_grid(&markdown_at(PLAN, 200)));
    assert!(!is_grid(&markdown_at(PLAN, 40)));
    assert!(is_grid(&markdown_at(PLAN, 200)));
}
