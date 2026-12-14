use super::render_block::render_block;
use crate::diff_theme::DiffColors;
use crate::highlight::{Highlighter, ThemeConfig, ThemeError};
use crate::markdown::MarkdownTheme;
use crate::render::code_frame::block_kind;
use crate::render::RenderContext;
use crate::tool_theme::ToolColors;
use crate::ui_theme::UiColors;
use ralph_core::code_frame::{BlockKind, Spacing};
use ralph_core::stream::blocks::OutputBlock;
use std::path::PathBuf;

pub struct BlockRenderer {
    pub(super) code_highlighter: Highlighter,
    pub(super) markdown: MarkdownTheme,
    pub(super) diff_colors: DiffColors,
    pub(super) tool_colors: ToolColors,
    pub(super) highlighting_enabled: bool,
    spec_ui: bool,
    links: ralph_core::program_status::MarkdownLinks,
    diagrams: Option<(PathBuf, UiColors)>,
    has_emitted_output: bool,
    spacing: Spacing,
}

fn counts(block: &OutputBlock, rendered: &str) -> bool {
    !matches!(block, OutputBlock::Text(_)) || !rendered.is_empty()
}

impl BlockRenderer {
    pub fn new(
        theme_config: Option<ThemeConfig>,
        highlighting_enabled: bool,
    ) -> Result<Self, ThemeError> {
        let markdown = MarkdownTheme::from_config(theme_config.as_ref());
        let diff_colors = theme_config
            .as_ref()
            .map(|config| *config.diff())
            .unwrap_or_default();
        let tool_colors = theme_config
            .as_ref()
            .map(|config| *config.tools())
            .unwrap_or_default();
        let code_highlighter = match theme_config {
            Some(config) => Highlighter::with_config(config)?,
            None => Highlighter::new(),
        };
        Ok(Self {
            code_highlighter,
            markdown,
            diff_colors,
            tool_colors,
            highlighting_enabled,
            spec_ui: true,
            links: ralph_core::program_status::MarkdownLinks::Visible,
            diagrams: None,
            has_emitted_output: false,
            spacing: Spacing::default(),
        })
    }

    pub fn with_links(mut self, links: ralph_core::program_status::MarkdownLinks) -> Self {
        self.links = links;
        self
    }

    #[cfg(test)]
    pub fn with_diagrams(mut self, dir: PathBuf, ui: UiColors) -> Self {
        self.diagrams = Some((dir, ui));
        self
    }

    pub fn set_diagrams(&mut self, dir: PathBuf, ui: UiColors) {
        self.diagrams = Some((dir, ui));
    }

    pub fn is_highlighting_enabled(&self) -> bool {
        self.highlighting_enabled
    }

    pub fn has_emitted_output(&self) -> bool {
        self.has_emitted_output
    }

    pub fn start_reply(&mut self) {
        self.spacing = Spacing::default();
    }

    pub fn set_spec_ui(&mut self, spec_ui: bool) {
        self.spec_ui = spec_ui;
    }

    pub fn render_context(&self) -> RenderContext<'_> {
        let ctx = RenderContext::new(&self.code_highlighter, self.highlighting_enabled)
            .with_links(self.links)
            .with_spec_ui(self.spec_ui)
            .with_diff(self.diff_colors)
            .with_tools(self.tool_colors);
        match &self.diagrams {
            Some((dir, ui)) => ctx.with_diagrams(dir.as_path(), *ui),
            None => ctx,
        }
    }

    pub fn render(&mut self, blocks: &[OutputBlock]) -> String {
        self.render_counted(blocks).0
    }

    pub fn render_visible(&mut self, blocks: &[OutputBlock]) -> Option<String> {
        let (rendered, any_counted) = self.render_counted(blocks);
        any_counted.then_some(rendered)
    }

    fn render_counted(&mut self, blocks: &[OutputBlock]) -> (String, bool) {
        let ctx = self.render_context();
        let markdown = self.highlighting_enabled.then_some(&self.markdown);
        let mut rendered = String::new();
        let mut any_counted = false;
        let mut emitted = self.has_emitted_output;
        let mut spacing = self.spacing;
        for block in blocks {
            let output = match block {
                OutputBlock::Separator if !emitted => String::new(),
                _ => render_block(&ctx, block, markdown),
            };
            let counted = match block {
                OutputBlock::Separator => emitted,
                _ => counts(block, &output),
            };
            let kind = match block {
                OutputBlock::Text(text) => block_kind(&ctx, &text.chunk.chunk_type),
                _ => BlockKind::Flow,
            };
            spacing.append(&mut rendered, &output, kind);
            any_counted |= counted;
            emitted |= counted;
        }
        self.has_emitted_output = emitted;
        self.spacing = spacing;
        (rendered, any_counted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{render_text_block_with, Viewport};
    use crate::ui_theme::UiColors;
    use ralph_core::chunk::ParsedChunk;

    #[test]
    fn block_renderer_with_diagrams_saves_oversized_mermaid_png_and_plain_omits_it() {
        let dir = tempfile::tempdir().unwrap();
        let src = "flowchart LR\n  A[\"very long first node\"] --> B[\"very long second node\"] --> C[\"very long third node\"]\n";
        let chunk = ParsedChunk::code(src, Some("mermaid".into()));

        let plain = BlockRenderer::new(None, true).unwrap();
        assert!(plain.render_context().diagrams.is_none());
        let plain_out = render_text_block_with(
            &plain
                .render_context()
                .with_viewport(Viewport::fixed(20, 24)),
            &chunk,
            None,
            &|_| None,
        );
        assert!(!plain_out.contains("mermaid:"), "{plain_out}");

        let with_dir = BlockRenderer::new(None, true)
            .unwrap()
            .with_diagrams(dir.path().to_path_buf(), UiColors::default());
        let mut ctx = with_dir
            .render_context()
            .with_viewport(Viewport::fixed(20, 24));
        let diagrams = ctx.diagrams.as_mut().expect("diagrams configured");
        assert_eq!(diagrams.dir, dir.path());
        diagrams.save = |_, _, _, out_dir| {
            let path = out_dir.join("saved.png");
            std::fs::write(&path, b"png").ok()?;
            Some(path)
        };
        let out = render_text_block_with(&ctx, &chunk, None, &|_| None);
        assert!(out.contains("saved.png"), "{out}");
        assert!(dir.path().join("saved.png").exists());
    }
}
