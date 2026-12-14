//! Shared rendering module for OutputBlock display.
//!
//! This module provides unified rendering utilities used by the stream processor.
//! By consolidating these functions, we ensure consistent output formatting.
//!
//! # Module Structure
//!
//! - `text`: Shared text block rendering (prose, code, diff)
//! - `utils`: Pure utility functions for line normalization, file grouping, etc.
//! - `tool_renderers`: Shared tool rendering functions for invocations and results
//!
//! # Design Principles
//!
//! 1. **Pure Functions**: All utilities are stateless and free of side effects
//! 2. **Shared Logic**: One implementation per rendering concern
//! 3. **Single Source of Truth**: No duplication between rendering paths
//! 4. **Data-Centric**: Renderers accept structured data, not processor references

pub(crate) mod code_frame;
mod hyperlink;
#[cfg(test)]
mod hyperlink_tests;
pub mod image;
mod link;
mod marker;
pub mod mermaid;
pub mod mermaid_picture;
pub(crate) mod pill;
pub(crate) mod pill_glyph;
#[cfg(test)]
mod pill_render_tests;
pub(crate) mod pill_style;
mod spec;
mod surface;
pub mod svg_picture;
mod table_records;
#[cfg(test)]
mod table_records_tests;
#[cfg(test)]
mod table_wrap_width_tests;
pub mod text;
pub mod tool_renderers;
pub mod utils;
mod wrap;

// Re-export commonly used functions for convenience
pub use utils::{
    extract_language_from_path, extract_line_number, group_files_by_directory,
    highlight_grep_match, normalize_cat_n_format,
};

pub(crate) use hyperlink::{prompt_plain, prompt_styled};
pub use image::ImageSettings;
pub(crate) use marker::COLOR_OFF;
pub(crate) use surface::{AnsiColor, TerminalSurface};
pub use wrap::{cap_wrap_width, wrap_width};

// Re-export text rendering
pub use text::{
    render_code_block, render_diff_block, render_markdown, render_markdown_with,
    render_text_block_with,
};

// Re-export tool renderer components
pub use tool_renderers::{
    ansi, render_bash_invocation, render_bash_result, render_default_invocation,
    render_default_result, render_glob_invocation, render_glob_result, render_grep_invocation,
    render_grep_result, render_read_invocation, render_read_result, render_todowrite_invocation,
    render_todowrite_result, GrepInvocationParams, NotebookEditParams, RenderContext,
    TodoDisplayItem, Viewport,
};

pub(crate) fn stdout_links(is_tty: bool) -> ralph_core::program_status::MarkdownLinks {
    use ralph_core::program_status::{resolve_links, RexBlock, Stdout, REX_BLOCK_ENV};
    let block = std::env::var(REX_BLOCK_ENV)
        .ok()
        .and_then(|raw| RexBlock::parse(&raw));
    resolve_links(Stdout::from_is_terminal(is_tty), block.as_ref())
}
