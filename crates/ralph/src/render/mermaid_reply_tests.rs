use std::path::Path;

use ralph_core::code_frame::Label;
use ralph_core::kitty::Placement;
use ralph_core::mermaid_file::Miss;

use crate::highlight::{Highlighter, ThemeConfig};
use crate::markdown::MarkdownTheme;
use crate::render::code_frame::framed;
use crate::render::tool_renderers::Diagrams;
use crate::render::{render_code_block, render_markdown, ImageSettings, RenderContext, Viewport};
use crate::ui_theme::UiColors;

const DIRECT: ImageSettings = ImageSettings {
    placement: Placement::Direct,
};
const TMUX: ImageSettings = ImageSettings {
    placement: Placement::Tmux,
};

fn png_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    png.extend_from_slice(&13u32.to_be_bytes());
    png.extend_from_slice(b"IHDR");
    png.extend_from_slice(&width.to_be_bytes());
    png.extend_from_slice(&height.to_be_bytes());
    png
}

fn context() -> (Highlighter, MarkdownTheme) {
    let highlighter = Highlighter::with_config(ThemeConfig::default()).unwrap();
    let theme = MarkdownTheme::default();
    (highlighter, theme)
}

#[test]
fn a_mermaid_reply_draws_a_picture_first_when_images_are_enabled() {
    let (highlighter, theme) = context();
    let mut ctx = RenderContext::terminal(&highlighter).with_viewport(Viewport::fixed(80, 30));
    ctx.images = Some(DIRECT);
    ctx.mermaid_picture = |_, _, _, room| {
        assert_eq!((room.cols, room.rows), (80, 30));
        Some(png_bytes(160, 80))
    };
    ctx.mermaid = |_, _| panic!("text renderer must not run when picture succeeds");

    let single = render_code_block(&ctx, "flowchart LR\n  A --> B", Some("mermaid"));
    assert!(single.starts_with("\x1b_G"), "{single:?}");
    assert!(!single.contains("── mermaid"), "{single:?}");
    assert!(single.ends_with("\x1b\\\n\n\n\n\n"), "{single:?}");

    let md = "Before.\n\n```mermaid\nflowchart LR\n  A --> B\n```\nAfter.\n";
    let rendered = render_markdown(&ctx, md, &theme);
    assert!(rendered.contains("\x1b_G"), "{rendered:?}");
    assert!(!rendered.contains("── mermaid"), "{rendered:?}");
    assert!(
        rendered.contains("\x1b\\\n\n\n\n\n\n"),
        "picture must keep one trailing blank row after its 5 image rows: {rendered:?}"
    );

    ctx.images = Some(TMUX);
    let tmux = render_code_block(&ctx, "flowchart LR\n  A --> B", Some("mermaid"));
    assert!(tmux.starts_with("\x1bPtmux;"), "{tmux:?}");
    assert!(tmux.contains('\u{10EEEE}'), "{tmux:?}");
}

#[test]
fn a_mermaid_reply_falls_back_to_text_when_the_picture_is_refused() {
    let (highlighter, _) = context();
    let mut ctx = RenderContext::terminal(&highlighter).with_viewport(Viewport::fixed(80, 30));
    ctx.images = Some(DIRECT);
    ctx.mermaid_picture = |_, _, _, _| None;
    ctx.mermaid = |_, _| Ok("TEXT-DIAGRAM".to_string());

    let out = render_code_block(&ctx, "flowchart LR\n  A --> B", Some("mermaid"));
    assert!(!out.contains("\x1b_G"), "{out:?}");
    assert_eq!(
        out,
        framed(&ctx, &Label::Language("mermaid"), "TEXT-DIAGRAM")
    );
}

#[test]
fn a_mermaid_reply_falls_back_to_miss_note_and_source_when_picture_and_text_both_fail() {
    let (highlighter, _) = context();
    let mut ctx = RenderContext::terminal(&highlighter).with_viewport(Viewport::fixed(88, 30));
    ctx.images = Some(DIRECT);
    ctx.mermaid_picture = |_, _, _, _| None;
    ctx.mermaid = |_, has| Err(Miss::TooWide { needs: 113, has });
    ctx.diagrams = Some(Diagrams {
        dir: Path::new("/s/diagrams"),
        ui: UiColors::default(),
        save: |_, _, _, dir| Some(dir.join("full.png")),
    });

    let out = render_code_block(&ctx, "flowchart LR\n  A --> B", Some("mermaid"));
    assert!(!out.contains("\x1b_G"), "{out:?}");
    assert!(
        out.contains("too big for this pane (needs 113 columns, has 86); full size:"),
        "{out:?}"
    );
    assert!(out.contains("/s/diagrams/full.png"), "{out:?}");
    assert!(out.contains("── mermaid "), "{out:?}");
}

#[test]
fn a_mermaid_reply_in_no_color_or_non_terminal_output_prints_the_raw_fence() {
    let (highlighter, _) = context();
    let mut ctx = RenderContext::plain(&highlighter);
    ctx.images = Some(DIRECT);
    ctx.mermaid_picture = |_, _, _, _| panic!("picture must not run when terminal is false");
    ctx.mermaid = |_, _| panic!("text diagram must not run when terminal is false");

    let out = render_code_block(&ctx, "flowchart LR\n  A --> B", Some("mermaid"));
    assert_eq!(out, "```mermaid\nflowchart LR\n  A --> B\n```");
}

#[test]
fn several_mermaid_diagrams_in_one_reply_each_fall_back_independently() {
    let (highlighter, theme) = context();
    let mut ctx = RenderContext::terminal(&highlighter).with_viewport(Viewport::fixed(80, 30));
    ctx.images = Some(TMUX);
    ctx.mermaid_picture = |src, _, _, _| src.contains("PIC").then(|| png_bytes(80, 32));
    ctx.mermaid = |src, has| {
        if src.contains("TXT") {
            Ok("TEXT-ONLY".to_string())
        } else {
            Err(Miss::TooWide { needs: 120, has })
        }
    };
    ctx.diagrams = Some(Diagrams {
        dir: Path::new("/s/diagrams"),
        ui: UiColors::default(),
        save: |_, _, _, dir| Some(dir.join("wide.png")),
    });

    let reply = "```mermaid\nPIC1\n```\n\n```mermaid\nPIC2\n```\n\n```mermaid\nTXT\n```\n\n```mermaid\nWIDE\n```\n";
    let out = render_markdown(&ctx, reply, &theme);
    assert_eq!(out.matches("a=T,U=1").count(), 2, "{out:?}");
    assert!(out.contains("TEXT-ONLY"), "{out:?}");
    assert!(
        out.contains("too big for this pane (needs 120 columns, has 78); full size:"),
        "{out:?}"
    );
    assert!(out.contains("/s/diagrams/wide.png"), "{out:?}");
}
