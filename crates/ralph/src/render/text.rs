//! Shared text block rendering functions.
//!
//! This module provides unified rendering for text blocks (prose, code, diff)
//! used by the stream processor during live execution.

use ralph_core::chunk::{parse_chunks, ChunkType, ParsedChunk};
use ralph_core::code_frame::{Label, Spacing};
use ralph_core::kitty::{split_apc, strip_kitty_apc, Piece, Placement};
use ralph_core::mermaid_file::miss_note;
use ralph_core::shell_format::{format_fence, is_shell_fence};

use ralph_core::stream::blocks::ImageFile;

use super::code_frame::{block_kind, body_width, framed, framed_diff};
use super::hyperlink::{index_labels, plain};
use super::image::{disk_image, draw_png, mermaid_room, render_with_markers, ImageBounds};
#[cfg(test)]
use super::link::mark_links;
use super::link::{plain_links, scan_links, Destination, Marked};
use super::marker::paint_links;
use super::pill::mark_pills;
pub(crate) use super::wrap::render_prose;
use super::wrap::wrap_width;
use super::RenderContext;
use crate::markdown::MarkdownTheme;
use ralph_core::program_status::MarkdownLinks;

pub fn render_text_block(
    ctx: &RenderContext<'_>,
    chunk: &ParsedChunk,
    markdown: Option<&MarkdownTheme>,
) -> String {
    render_text_block_with(ctx, chunk, markdown, &disk_image)
}

pub fn render_text_block_with(
    ctx: &RenderContext<'_>,
    chunk: &ParsedChunk,
    markdown: Option<&MarkdownTheme>,
    lookup: &dyn Fn(&str) -> Option<ImageFile>,
) -> String {
    match &chunk.chunk_type {
        ChunkType::Prose => {
            let styled = markdown.filter(|_| ctx.terminal);
            let width = wrap_width(ctx.viewport.termimad_size().0.into());
            match ctx.images {
                None => styled.map_or_else(
                    || render_plain_prose(&chunk.content, ctx.links, width),
                    |theme| render_styled_prose(theme, &chunk.content, width, ctx.links),
                ),
                Some(images) => {
                    let bounds = ImageBounds::from(ctx.viewport);
                    let content = if images.placement == Placement::Tmux {
                        strip_kitty_apc(&chunk.content)
                    } else {
                        chunk.content.clone()
                    };
                    apc_in_place(&content, |piece| {
                        render_with_markers(piece, images, bounds, lookup, |text| {
                            styled.map_or_else(
                                || render_plain_prose(text, ctx.links, width),
                                |theme| render_styled_prose(theme, text, width, ctx.links),
                            )
                        })
                    })
                }
            }
        }
        ChunkType::Code { language } => render_code_block(ctx, &chunk.content, language.as_deref()),
        ChunkType::Diff => render_diff_block(ctx, &chunk.content),
        ChunkType::Directive { verb, target } => {
            render_directive_block(ctx, &chunk.content, verb, target)
        }
    }
}

fn apc_in_place(content: &str, render_text: impl Fn(&str) -> String) -> String {
    let pieces = split_apc(content);
    let mut out = String::new();
    for (index, piece) in pieces.iter().enumerate() {
        match piece {
            Piece::Text(text) => out.push_str(&render_text(text)),
            Piece::Apc(raw) => {
                out.push_str(raw);
                let control = raw.trim_start_matches("\x1b_G").split(';').next();
                let continues = control.is_some_and(|c| c.split(',').any(|key| key == "m=1"));
                let needs_line_end = match pieces.get(index + 1) {
                    Some(Piece::Text(next)) => !next.starts_with('\n'),
                    Some(Piece::Apc(next)) => {
                        let next_control = next.trim_start_matches("\x1b_G").split(';').next();
                        !control.is_some_and(|c| c.split(',').any(|key| key == "a=d"))
                            && next_control.is_some_and(|c| c.split(',').any(|key| key == "a=T"))
                    }
                    None => false,
                };
                if !continues && needs_line_end {
                    out.push('\n');
                }
            }
        }
    }
    out
}

fn render_plain_prose(text: &str, links: MarkdownLinks, width: usize) -> String {
    if links == MarkdownLinks::Visible {
        return plain_links(text);
    }
    index_labels(scan_links(text, links), false).map_or_else(
        || plain_links(text),
        |(source, spans)| plain(&source, &spans, width),
    )
}

fn marked_prose(theme: &MarkdownTheme, text: &str, links: MarkdownLinks) -> Marked {
    let mut marked = scan_links(text, links);
    if theme.emphasis {
        marked.text = mark_pills(&marked.text, theme.pill_style);
    }
    marked
}

fn render_styled_prose(
    theme: &MarkdownTheme,
    text: &str,
    width: usize,
    links: MarkdownLinks,
) -> String {
    let marked = marked_prose(theme, text, links);
    let rendered = if marked
        .destinations
        .iter()
        .any(|destination| matches!(destination, Destination::Click(_)))
    {
        index_labels(marked, true).map_or_else(
            || {
                render_prose(
                    &theme.skin,
                    &marked_prose(theme, text, MarkdownLinks::Visible).text,
                    width,
                )
            },
            |(source, spans)| super::wrap::render_linked_prose(&theme.skin, &source, width, &spans),
        )
    } else {
        render_prose(&theme.skin, &marked.text, width)
    };
    paint_links(&enhance_tables(&rendered), &theme.palette)
}

pub fn render_markdown(ctx: &RenderContext<'_>, text: &str, markdown: &MarkdownTheme) -> String {
    let ctx = ctx.refreshed();
    let mut spacing = Spacing::default();
    let mut out = String::new();
    for chunk in parse_chunks(text) {
        let rendered = render_text_block(&ctx, &chunk, Some(markdown));
        let rendered = match chunk.chunk_type {
            ChunkType::Prose => rendered,
            _ => rendered + "\n",
        };
        spacing.append(&mut out, &rendered, block_kind(&ctx, &chunk.chunk_type));
    }
    out
}

// --- Table enhancement (post-processing) ---

fn is_table_line(line: &str) -> bool {
    line.contains('│') || line.contains('├')
}

fn is_separator_line(line: &str) -> bool {
    line.contains('├')
}

fn map_border_chars(separator: &str, left: char, cross: char, right: char) -> String {
    separator
        .chars()
        .map(|ch| match ch {
            '├' => left,
            '┼' => cross,
            '┤' => right,
            _ => ch,
        })
        .collect()
}

fn derive_top_border(separator: &str) -> String {
    map_border_chars(separator, '┌', '┬', '┐')
}

fn derive_bottom_border(separator: &str) -> String {
    map_border_chars(separator, '└', '┴', '┘')
}

pub(super) fn enhance_tables(rendered: &str) -> String {
    let lines: Vec<&str> = rendered.lines().collect();

    // Phase 1: Find table regions (start inclusive, end exclusive)
    let mut regions: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if is_table_line(lines[i]) {
            let start = i;
            while i < lines.len() && is_table_line(lines[i]) {
                i += 1;
            }
            regions.push((start, i));
        } else {
            i += 1;
        }
    }

    // Phase 2: Process each region back-to-front (keeps indices stable)
    let mut result_lines: Vec<String> = lines.iter().map(|l| l.to_string()).collect();

    for &(start, end) in regions.iter().rev() {
        let separator_idx = (start..end).find(|&idx| is_separator_line(&result_lines[idx]));

        if let Some(sep_idx) = separator_idx {
            let bottom = derive_bottom_border(&result_lines[sep_idx]);
            let top = derive_top_border(&result_lines[sep_idx]);
            result_lines.insert(end, bottom);
            result_lines.insert(start, top);
        }
    }

    let mut result = result_lines.join("\n");
    if rendered.ends_with('\n') {
        result.push('\n');
    }
    result
}

pub fn render_code_block(ctx: &RenderContext<'_>, content: &str, language: Option<&str>) -> String {
    let lang_suffix = language.filter(|l| !l.is_empty()).unwrap_or("");
    let label = if lang_suffix.is_empty() {
        Label::Bare
    } else {
        Label::Language(lang_suffix)
    };

    let mut note = String::new();
    if ctx.terminal && language == Some("mermaid") {
        if let Some(images) = ctx.images {
            let bounds = ImageBounds::from(ctx.viewport);
            let room = mermaid_room(bounds);
            if let Some(drawn) =
                (ctx.mermaid_picture)(content, ctx.highlighter.theme(), &ctx.ui, room)
                    .and_then(|png| draw_png(&png, images, bounds))
            {
                return drawn;
            }
        }
        match (ctx.mermaid)(content, body_width(ctx)) {
            Ok(diagram) => return framed(ctx, &label, &diagram),
            Err(miss) => {
                if let Some(diagrams) = ctx.diagrams {
                    let theme = ctx.highlighter.theme();
                    let saved = (diagrams.save)(content, theme, &diagrams.ui, diagrams.dir);
                    note = miss_note(miss, saved.as_deref());
                }
            }
        }
    }
    if ctx.terminal && ctx.spec_ui && language == Some("spec") {
        if let Some(rendered) = super::spec::render_spec_block(ctx, content) {
            return rendered;
        }
    }

    let formatted = (is_shell_fence(language) && !content.contains('\x1b'))
        .then(|| format_fence(content, body_width(ctx)))
        .flatten();
    let (content, language) = match formatted.as_deref() {
        Some(formatted) => (formatted, Some("sh")),
        None => (content, language),
    };

    let highlight = |text: &str| {
        if ctx.terminal {
            ctx.highlighter.highlight_foreground(text, language)
        } else {
            text.to_string()
        }
    };
    let shown = if ctx.images.is_some() {
        apc_in_place(content, highlight)
    } else {
        highlight(content)
    };

    if ctx.terminal {
        note + &framed(ctx, &label, &shown)
    } else {
        format!("```{lang_suffix}\n{shown}\n```")
    }
}

pub fn render_diff_block(ctx: &RenderContext<'_>, content: &str) -> String {
    if ctx.terminal {
        framed_diff(ctx, &Label::Language("diff"), content)
    } else {
        format!("```diff\n{content}\n```")
    }
}

fn render_directive_block(
    _ctx: &RenderContext<'_>,
    _payload: &str,
    _verb: &str,
    _target: &str,
) -> String {
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::strip_ansi;
    use crate::highlight::{Highlighter, ThemeConfig};
    use crate::render::tool_renderers::{Diagrams, SaveDiagram};
    use crate::render::Viewport;
    use ralph_core::mermaid_file::{miss_note, Miss};
    use std::path::Path;

    fn create_test_context() -> (Highlighter, MarkdownTheme) {
        let highlighter = Highlighter::with_config(ThemeConfig::default()).unwrap();
        let skin = MarkdownTheme::default();
        (highlighter, skin)
    }

    const APC: &str = "\x1b_Gf=100,a=T;QQ==\x1b\\";

    fn prose_at(cols: u16) -> String {
        let (highlighter, skin) = create_test_context();
        let mut ctx =
            RenderContext::terminal(&highlighter).with_viewport(Viewport::fixed(cols, 24));
        ctx.images = None;
        let chunk = ParsedChunk::prose(format!("{}\n", "word ".repeat(40)));
        render_text_block(&ctx, &chunk, Some(&skin))
    }

    #[test]
    fn prose_wraps_at_the_viewport_width() {
        let (_, skin) = create_test_context();
        for cols in [60, 100] {
            let text = format!("{}\n", "word ".repeat(40));
            let expected = paint_links(
                &enhance_tables(&render_prose(
                    &skin.skin,
                    &mark_links(&text),
                    wrap_width(cols.into()),
                )),
                &skin.palette,
            );
            assert_eq!(prose_at(cols), expected);
        }
        assert_ne!(prose_at(60), prose_at(100));
    }

    #[test]
    fn animation_commands_remain_adjacent_on_replay() {
        let content = "\x1b_Ga=d,d=I,i=1;\x1b\\\x1b_Ga=T,i=1;AA==\x1b\\\x1b_Ga=a,i=1,r=1,z=10;\x1b\\\x1b_Ga=f,i=1;AA==\x1b\\\x1b_Ga=a,i=1,s=3;\x1b\\\n";
        assert_eq!(apc_in_place(content, str::to_string), content);
    }

    fn cell_display(text: &str, images: bool) -> String {
        let (highlighter, skin) = create_test_context();
        let mut ctx = RenderContext::plain(&highlighter);
        ctx.images = images.then_some(crate::render::ImageSettings {
            placement: Placement::Direct,
        });
        crate::render::image::render_cell_display(&ctx, text, &skin)
    }

    #[test]
    fn cell_apc_renders_inside_the_result_block() {
        let text = format!("```shell\nprintf x\n```\n```result\n{APC}\n```\n");
        let out = cell_display(&text, true);
        assert_eq!(out.matches("```").count(), 4, "{out:?}");
        assert_eq!(out.matches(APC).count(), 1, "{out:?}");
        let apc = out.find(APC).unwrap();
        assert!(out[..apc].ends_with("```result\n"), "{out:?}");
        assert!(out[apc + APC.len()..].starts_with("\n```"), "{out:?}");
    }

    #[test]
    fn cell_apc_without_line_end_gets_one() {
        let text = format!("```result\n{APC}tail\n```\n");
        let out = cell_display(&text, true);
        assert!(out.contains(&format!("{APC}\ntail")), "{out:?}");
    }

    #[test]
    fn cell_apc_continuation_chunks_stay_adjacent() {
        let first = "\x1b_Gm=1;QQ==\x1b\\";
        let last = "\x1b_Gm=0;QQ==\x1b\\";
        let text = format!("```result\n{first}{last}\n```\n");
        let out = cell_display(&text, true);
        assert!(out.contains(&format!("{first}{last}")), "{out:?}");
    }

    #[test]
    fn cell_without_apc_keeps_four_fences() {
        let text = "```shell\necho hi\n```\n```result\nhi\n```\n";
        for images in [true, false] {
            let out = cell_display(text, images);
            assert_eq!(out.matches("```").count(), 4, "{out:?}");
            assert_eq!(out.matches("hi").count(), 2, "{out:?}");
        }
    }

    #[test]
    fn plain_prose_renders_image_markers_when_images_are_on() {
        let (highlighter, skin) = create_test_context();
        let mut ctx = RenderContext::plain(&highlighter);
        ctx.images = Some(crate::render::ImageSettings {
            placement: Placement::Direct,
        });
        let chunk = ParsedChunk {
            chunk_type: ChunkType::Prose,
            content: "see **this** ![x](/no/such.png) ok".to_string(),
        };
        let expected = "see **this** \n[image: x (/no/such.png)]\n ok";
        assert_eq!(render_text_block(&ctx, &chunk, Some(&skin)), expected);
        assert_eq!(render_text_block(&ctx, &chunk, None), expected);
    }

    const TOO_WIDE: Miss = Miss::TooWide {
        needs: 114,
        has: 46,
    };

    fn too_wide_with_store(highlighter: &Highlighter, save: SaveDiagram) -> String {
        let mut ctx = RenderContext::terminal(highlighter);
        ctx.mermaid = |_, _| Err(TOO_WIDE);
        ctx.diagrams = Some(Diagrams {
            dir: Path::new("/s/diagrams"),
            ui: crate::ui_theme::UiColors::default(),
            save,
        });
        render_code_block(&ctx, "graph TD\nA-->B", Some("mermaid"))
    }

    fn source_frame(highlighter: &Highlighter) -> String {
        framed(
            &RenderContext::terminal(highlighter),
            &Label::Language("mermaid"),
            &highlighter.highlight_foreground("graph TD\nA-->B", Some("mermaid")),
        )
    }

    #[test]
    fn too_wide_mermaid_with_a_store_shows_note_path_and_source() {
        let (highlighter, _) = create_test_context();
        let shown = too_wide_with_store(&highlighter, |_, _, _, dir| Some(dir.join("abc.png")));
        let note = miss_note(TOO_WIDE, Some(Path::new("/s/diagrams/abc.png")));
        assert_eq!(shown, note + &source_frame(&highlighter));
    }

    #[test]
    fn a_failed_full_size_picture_still_shows_note_and_source() {
        let (highlighter, _) = create_test_context();
        let shown = too_wide_with_store(&highlighter, |_, _, _, _| None);
        assert_eq!(
            shown,
            miss_note(TOO_WIDE, None) + &source_frame(&highlighter)
        );
    }

    #[test]
    fn a_fitting_mermaid_never_saves_a_file() {
        let (highlighter, _) = create_test_context();
        let mut ctx = RenderContext::terminal(&highlighter);
        ctx.mermaid = |_, _| Ok("DIAGRAM".to_string());
        ctx.diagrams = Some(Diagrams {
            dir: Path::new("/s/diagrams"),
            ui: crate::ui_theme::UiColors::default(),
            save: |_, _, _, _| panic!("saved a diagram that fits"),
        });
        assert_eq!(
            render_code_block(&ctx, "graph TD", Some("mermaid")),
            framed(&ctx, &Label::Language("mermaid"), "DIAGRAM")
        );
    }

    #[test]
    fn mermaid_block_uses_renderer_and_falls_back_to_highlight() {
        let (highlighter, _) = create_test_context();
        let mut ctx = RenderContext::terminal(&highlighter);
        ctx.mermaid = |_, _| Ok("DIAGRAM".to_string());
        assert_eq!(
            render_code_block(&ctx, "graph TD\nA-->B", Some("mermaid")),
            framed(&ctx, &Label::Language("mermaid"), "DIAGRAM")
        );
        ctx.mermaid = |_, _| Err(Miss::NoText);
        let fallback = render_code_block(&ctx, "graph TD\nA-->B", Some("mermaid"));
        assert_eq!(
            fallback,
            framed(
                &ctx,
                &Label::Language("mermaid"),
                &highlighter.highlight_foreground("graph TD\nA-->B", Some("mermaid"))
            )
        );
        let plain = RenderContext::plain(&highlighter);
        assert_eq!(
            render_code_block(&plain, "graph TD", Some("mermaid")),
            "```mermaid\ngraph TD\n```"
        );
    }

    #[test]
    fn render_markdown_plain_keeps_source_text() {
        let (highlighter, skin) = create_test_context();
        let ctx = RenderContext::plain(&highlighter);
        let text = "[worker A · done]\n# Title\n\n```rust\nfn main() {}\n```\nend";
        let rendered = render_markdown(&ctx, text, &skin);
        assert!(!rendered.contains('\x1b'));
        assert!(rendered.contains("[worker A · done]"));
        assert!(rendered.contains("# Title"));
        assert!(rendered.contains("```rust\nfn main() {}\n```\n"));
        assert!(rendered.contains("end"));
    }

    #[test]
    fn render_markdown_terminal_styles_prose_and_code() {
        let (highlighter, skin) = create_test_context();
        let ctx = RenderContext::terminal(&highlighter);
        let text = "[worker A · done]\n# Title\n\n```rust\nfn main() {}\n```\n";
        let rendered = render_markdown(&ctx, text, &skin);
        assert!(rendered.contains("[worker A · done]"));
        assert!(!rendered.contains("# Title"));
        assert!(rendered.contains("\x1b["));
        assert!(rendered.contains("── rust "));
        assert!(!rendered.contains("```"));
        assert!(!rendered.contains("fn main() {}"));
    }

    #[test]
    fn no_color_plain_render_leaves_diffstat_uncolored() {
        // Callers set terminal=false when NO_COLOR is set or stdout is not a tty.
        let (highlighter, skin) = create_test_context();
        let ctx = RenderContext::plain(&highlighter);
        let content = "\
changed in worker GUZ-628 since spawn
 link.rs | 12 ++++--
 9 files changed, 161 insertions(+), 86 deletions(-)
";
        let chunk = ParsedChunk {
            chunk_type: ChunkType::Prose,
            content: content.to_string(),
        };
        assert_eq!(render_text_block(&ctx, &chunk, Some(&skin)), content);
    }

    #[test]
    fn terminal_render_colors_worker_diffstat_blocks() {
        let (highlighter, skin) = create_test_context();
        let ctx = RenderContext::terminal(&highlighter);
        let content = "\
changed in worker GUZ-628 since spawn
 link.rs | 12 ++++--
 9 files changed, 161 insertions(+), 86 deletions(-)
changed in worker GUZ-628 during turn 6
 b.rs | 3 ---
 1 file changed, 1 deletion(-)
";
        let chunk = ParsedChunk {
            chunk_type: ChunkType::Prose,
            content: content.to_string(),
        };
        let rendered = render_text_block(&ctx, &chunk, Some(&skin));
        assert!(rendered.contains("since spawn") && rendered.contains("during turn 6"));
        assert!(
            rendered.contains("\x1b[32m++++") && rendered.contains("\x1b[31m--"),
            "{rendered}"
        );
        assert!(
            rendered.contains("\x1b[32m161") && rendered.contains("\x1b[31m86"),
            "{rendered}"
        );
        assert!(rendered.contains("\x1b[31m---"), "{rendered}");
    }

    #[test]
    fn test_render_prose_plain() {
        let (highlighter, skin) = create_test_context();
        let ctx = RenderContext::plain(&highlighter);
        let chunk = ParsedChunk {
            chunk_type: ChunkType::Prose,
            content: "Hello, world!".to_string(),
        };

        let result = render_text_block(&ctx, &chunk, Some(&skin));
        assert_eq!(result, "Hello, world!");
    }

    #[test]
    fn test_render_prose_terminal_with_skin() {
        let (highlighter, skin) = create_test_context();
        let ctx = RenderContext::terminal(&highlighter);
        let chunk = ParsedChunk {
            chunk_type: ChunkType::Prose,
            content: "**bold** text".to_string(),
        };

        let result = render_text_block(&ctx, &chunk, Some(&skin));
        // Should contain the text and possibly ANSI codes
        assert!(result.contains("bold"));
        assert!(result.contains("text"));
    }

    #[test]
    fn test_render_prose_terminal_without_skin() {
        let (highlighter, _skin) = create_test_context();
        let ctx = RenderContext::terminal(&highlighter);
        let chunk = ParsedChunk {
            chunk_type: ChunkType::Prose,
            content: "plain prose".to_string(),
        };

        let result = render_text_block(&ctx, &chunk, None);
        assert_eq!(result, "plain prose");
    }

    #[test]
    fn test_render_code_plain() {
        let (highlighter, skin) = create_test_context();
        let ctx = RenderContext::plain(&highlighter);
        let chunk = ParsedChunk {
            chunk_type: ChunkType::Code {
                language: Some("rust".to_string()),
            },
            content: "fn main() {}".to_string(),
        };

        let result = render_text_block(&ctx, &chunk, Some(&skin));
        assert!(result.starts_with("```rust\n"));
        assert!(result.contains("fn main() {}"));
        assert!(result.ends_with("\n```"));
    }

    #[test]
    fn test_render_code_no_language() {
        let (highlighter, skin) = create_test_context();
        let ctx = RenderContext::plain(&highlighter);
        let chunk = ParsedChunk {
            chunk_type: ChunkType::Code { language: None },
            content: "some code".to_string(),
        };

        let result = render_text_block(&ctx, &chunk, Some(&skin));
        assert!(result.starts_with("```\n"));
        assert!(result.contains("some code"));
    }

    #[test]
    fn test_render_code_terminal() {
        let (highlighter, skin) = create_test_context();
        let ctx = RenderContext::terminal(&highlighter);
        let chunk = ParsedChunk {
            chunk_type: ChunkType::Code {
                language: Some("rust".to_string()),
            },
            content: "fn main() {}".to_string(),
        };

        let result = render_text_block(&ctx, &chunk, Some(&skin));
        assert!(result.contains("── rust "));
        // Content is present (may be interspersed with ANSI codes)
        assert!(result.contains("fn"));
        assert!(result.contains("main"));
        // Terminal mode includes ANSI codes for syntax highlighting
        assert!(result.contains("\x1b["));
    }

    #[test]
    fn test_render_diff_plain() {
        let (highlighter, skin) = create_test_context();
        let ctx = RenderContext::plain(&highlighter);
        let chunk = ParsedChunk {
            chunk_type: ChunkType::Diff,
            content: "+added\n-removed".to_string(),
        };

        let result = render_text_block(&ctx, &chunk, Some(&skin));
        assert!(result.starts_with("```diff\n"));
        assert!(result.contains("+added"));
        assert!(result.contains("-removed"));
        assert!(result.ends_with("\n```"));
    }

    #[test]
    fn test_render_diff_terminal() {
        let (highlighter, skin) = create_test_context();
        let ctx = RenderContext::terminal(&highlighter);
        let chunk = ParsedChunk {
            chunk_type: ChunkType::Diff,
            content: "+added\n-removed".to_string(),
        };

        let result = render_text_block(&ctx, &chunk, Some(&skin));
        assert!(result.contains("── diff "));
        // Should contain ANSI codes for diff coloring
        assert!(result.contains("\x1b["));
    }

    // --- Table enhancement tests ---

    #[test]
    fn test_is_table_line() {
        assert!(is_table_line("│Feature│Status│"));
        assert!(is_table_line("├───────┼──────┤"));
        assert!(!is_table_line("just text"));
        assert!(!is_table_line(""));
    }

    #[test]
    fn test_is_separator_line() {
        assert!(is_separator_line("├───────┼──────┤"));
        assert!(!is_separator_line("│Feature│Status│"));
        assert!(!is_separator_line("just text"));
    }

    #[test]
    fn test_derive_top_border() {
        assert_eq!(derive_top_border("├───────┼──────┤"), "┌───────┬──────┐");
    }

    #[test]
    fn test_derive_bottom_border() {
        assert_eq!(derive_bottom_border("├───────┼──────┤"), "└───────┴──────┘");
    }

    #[test]
    fn test_enhance_tables_no_table() {
        let input = "Hello world\nNo tables here";
        assert_eq!(enhance_tables(input), input);
    }

    #[test]
    fn test_enhance_tables_full() {
        let input = "│Feature│Status│\n├───────┼──────┤\n│Auth   │Done  │";
        let result = enhance_tables(input);
        let lines: Vec<&str> = result.lines().collect();
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0], "┌───────┬──────┐");
        assert_eq!(lines[1], "│Feature│Status│");
        assert_eq!(lines[2], "├───────┼──────┤");
        assert_eq!(lines[3], "│Auth   │Done  │");
        assert_eq!(lines[4], "└───────┴──────┘");
    }

    #[test]
    fn test_enhance_tables_preserves_surrounding_text() {
        let input = "Before\n│A│B│\n├─┼─┤\n│C│D│\nAfter";
        let result = enhance_tables(input);
        assert!(result.starts_with("Before\n"));
        assert!(result.ends_with("\nAfter"));
        assert!(result.contains("┌"));
        assert!(result.contains("┘"));
    }

    #[test]
    fn test_enhance_tables_no_separator() {
        let input = "│A│B│\n│C│D│";
        let result = enhance_tables(input);
        // Without a separator, no borders are added, cells are unchanged
        assert!(result.contains("│A│B│"));
        assert!(!result.contains("┌"));
    }

    #[test]
    fn test_enhance_tables_trailing_newline_preserved() {
        let input = "│A│B│\n├─┼─┤\n│C│D│\n";
        let result = enhance_tables(input);
        assert!(result.ends_with('\n'));
    }

    #[test]
    fn test_enhance_tables_multiple_tables() {
        let input = "│A│B│\n├─┼─┤\n│C│D│\ntext\n│E│F│\n├─┼─┤\n│G│H│";
        let result = enhance_tables(input);
        // Both tables should have top and bottom borders
        let top_count = result.matches('┌').count();
        let bottom_count = result.matches('└').count();
        assert_eq!(top_count, 2);
        assert_eq!(bottom_count, 2);
    }

    // --- Directive rendering tests ---

    #[test]
    fn test_render_directive_returns_empty() {
        let (highlighter, _skin) = create_test_context();
        let ctx = RenderContext::terminal(&highlighter);
        let result = render_directive_block(&ctx, "Please review this", "ask", "reviewer");
        assert!(result.is_empty());
    }

    #[test]
    fn test_render_directive_plain_returns_empty() {
        let (highlighter, _skin) = create_test_context();
        let ctx = RenderContext::plain(&highlighter);
        let result = render_directive_block(&ctx, "Please review this", "ask", "reviewer");
        assert!(result.is_empty());
    }

    #[test]
    fn test_render_directive_via_render_text_block_returns_empty() {
        let (highlighter, skin) = create_test_context();
        let ctx = RenderContext::plain(&highlighter);
        let chunk = ParsedChunk::directive("Review please", "ask", "reviewer");
        let result = render_text_block(&ctx, &chunk, Some(&skin));
        assert!(result.is_empty());
    }

    fn fence_body(fence: &str) -> &str {
        let body = fence.split_once('\n').unwrap().1;
        body.strip_suffix("\n```").unwrap()
    }

    fn bash_tool_body(output: &str) -> &str {
        let body = output.split_once("```sh\n").unwrap().1;
        body.strip_suffix("```\n").unwrap().trim_end_matches('\n')
    }

    fn framed_body(frame: &str) -> String {
        let plain = strip_ansi(frame);
        let rows: Vec<&str> = plain.lines().collect();
        rows[2..rows.len() - 1]
            .iter()
            .map(|row| row.strip_prefix("  ").unwrap())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn bash_fence_renders_like_bash_tool_call() {
        let (highlighter, _) = create_test_context();
        for terminal in [false, true] {
            let mut ctx = RenderContext::new(&highlighter, terminal);
            ctx.width = 5;
            ctx.images = None;
            let fence = render_code_block(&ctx, "a && b && c", Some("bash"));
            let tool = crate::render::render_bash_invocation(&ctx, "a && b && c");
            if terminal {
                let (_, framed) = tool.split_once('\n').unwrap();
                assert_eq!(framed_body(&fence), framed_body(framed));
            } else {
                assert!(fence.starts_with("```bash\n"), "{fence:?}");
                assert_eq!(fence_body(&fence), bash_tool_body(&tool));
            }
        }
    }

    #[test]
    fn shell_fence_keeps_semicolon_but_bash_tool_does_not() {
        let (highlighter, _) = create_test_context();
        let ctx = RenderContext::plain(&highlighter);
        let fence = render_code_block(&ctx, "a; b", Some("sh"));
        assert_eq!(fence, "```sh\na;\nb\n```");
        let tool = crate::render::render_bash_invocation(&ctx, "a; b");
        assert_eq!(tool, "> Bash\n```sh\na\nb\n```\n");
    }

    #[test]
    fn unparsable_shell_fence_is_unchanged() {
        let (highlighter, _) = create_test_context();
        let ctx = RenderContext::plain(&highlighter);
        let fence = render_code_block(&ctx, "a ||", Some("zsh"));
        assert_eq!(fence, "```zsh\na ||\n```");
    }

    #[test]
    fn non_shell_fence_is_unchanged() {
        let (highlighter, _) = create_test_context();
        let ctx = RenderContext::plain(&highlighter);
        let fence = render_code_block(&ctx, "a; b", Some("rust"));
        assert_eq!(fence, "```rust\na; b\n```");
    }

    #[test]
    fn shell_fence_pipe_ends_the_line_but_bash_tool_keeps_its_prefix() {
        let (highlighter, _) = create_test_context();
        let mut ctx = RenderContext::plain(&highlighter);
        ctx.width = 4;
        let fence = render_code_block(&ctx, "a | b", Some("bash"));
        assert_eq!(fence, "```bash\na |\n  b\n```");
        let tool = crate::render::render_bash_invocation(&ctx, "a | b");
        assert_eq!(tool, "> Bash\n```sh\na\n  | b\n```\n");
    }

    #[test]
    fn shell_fence_with_an_escape_sequence_is_unchanged() {
        let (highlighter, _) = create_test_context();
        let ctx = RenderContext::plain(&highlighter);
        let fence = render_code_block(&ctx, "a; b\x1b[0m", Some("sh"));
        assert_eq!(fence, "```sh\na; b\x1b[0m\n```");
    }

    #[test]
    fn diff_block_uses_the_context_diff_colors() {
        let highlighter = Highlighter::with_config(ThemeConfig::default()).unwrap();
        let ctx = RenderContext::terminal(&highlighter).with_diff(crate::diff_theme::test_colors());
        let out = render_diff_block(&ctx, "+a");
        assert!(out.contains("\x1b[94m+a"));
    }

    #[test]
    fn diff_block_has_no_escape_byte_when_color_is_off() {
        let highlighter = Highlighter::with_config(ThemeConfig::default()).unwrap();
        let ctx = RenderContext::plain(&highlighter);
        assert!(!render_diff_block(&ctx, "+a\n-b\n@@ -1 @@").contains('\x1b'));
    }

    #[test]
    fn spec_block_falls_back_to_code_frame_when_spec_ui_is_disabled() {
        let highlighter = Highlighter::with_config(ThemeConfig::default()).unwrap();
        let spec = r#"{"root":"c","elements":{"c":{"type":"Card","props":{"title":"Status","tone":"ok"},"children":[]}}}"#;
        let on = render_code_block(
            &RenderContext::terminal(&highlighter).with_spec_ui(true),
            spec,
            Some("spec"),
        );
        let off = render_code_block(
            &RenderContext::terminal(&highlighter).with_spec_ui(false),
            spec,
            Some("spec"),
        );
        assert!(
            on.contains("Status") && !on.contains("\"elements\""),
            "{on}"
        );
        assert!(off.contains("\"elements\""), "{off}");
    }
}
