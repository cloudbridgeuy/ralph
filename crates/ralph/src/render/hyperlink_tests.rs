use super::hyperlink::Target;
use super::link::{plain_links, scan_links};
use ralph_core::program_status::{resolve_links, MarkdownLinks, RexBlock, Stdout};

#[test]
fn only_rex_tty_enables_links() {
    let block = RexBlock::parse("pane");
    assert_eq!(
        resolve_links(Stdout::Tty, block.as_ref()),
        MarkdownLinks::Rex
    );
    assert_eq!(
        resolve_links(Stdout::NotTty, block.as_ref()),
        MarkdownLinks::Visible
    );
    assert_eq!(resolve_links(Stdout::Tty, None), MarkdownLinks::Visible);
    assert_eq!(
        resolve_links(Stdout::Tty, RexBlock::parse("").as_ref()),
        MarkdownLinks::Visible
    );
}

#[test]
fn targets_preserve_fragments_and_reject_controls() {
    for (raw, expected) in [
        ("/tmp/é%#L10-L20", "file:///tmp/%C3%A9%25#L10-L20"),
        ("https://a/b?q=1#top", "https://a/b?q=1#top"),
        ("file:///tmp/a%20b", "file:///tmp/a%20b"),
        ("file://host/tmp/a", "file://host/tmp/a"),
        ("HTTPS://a/b", "HTTPS://a/b"),
        ("https://a/A_(b)", "https://a/A_(b)"),
    ] {
        assert_eq!(
            Target::parse(raw).map(|t| t.to_string()),
            Some(expected.to_string())
        );
    }
    for raw in [
        "https://a/\x07",
        "https://a/\x1b\\",
        "https://a/\x1b[2J",
        "https://a/\u{9b}",
        "https://a/\u{202e}",
        "https://a/\u{061c}",
        "https://a/\u{200b}",
        "https://a/%zz",
        "https://a:bad/x",
        "https://a:/x",
        "https://a:65536/x",
        "https:///x",
        "file://host",
        "file:////tmp/x",
        "https://a/\u{2060}",
        "//host/x",
        "javascript://a",
        "https://a/\\b",
    ] {
        assert!(Target::parse(raw).is_none(), "{raw:?}");
    }
}

#[test]
fn plain_links_show_the_destination() {
    assert_eq!(
        plain_links("see [docs](https://a) now"),
        "see docs ↗ https://a now"
    );
}

#[test]
fn hostile_labels_and_fallbacks_cannot_emit_osc() {
    let text = plain_links("[x\x1b]8;;evil\x07](bad\x1b]8;;evil\x07) raw\x1b]8;;evil\x07");
    assert!(!text.contains('\x1b') && !text.contains('\x07'), "{text:?}");
}

#[test]
fn scanner_emits_checked_targets_before_escaping() {
    let marked = scan_links(
        "[ok](https://a) [bad](https://a/\u{200b})",
        MarkdownLinks::Rex,
    );
    assert_eq!(marked.destinations.len(), 2);
    let visible: String = marked
        .text
        .chars()
        .filter(|ch| !super::marker::MARKERS.contains(ch))
        .collect();
    assert_eq!(visible, "ok ↗ bad ↗ https://a/");
}

#[test]
fn ordinary_prose_preserves_bidi_and_neutralizes_controls() {
    let marks = "\u{061c}\u{200f}\u{2066}\u{2069}\u{202a}\u{202c}";
    let text = format!("{marks} a\x1b\x07\u{9b}\n\t`b\x1b`\u{200b}");
    assert_eq!(
        plain_links(&text),
        format!("{marks} a\\x1b\\x07\\x9b\n\t`b\\x1b`")
    );
}

#[test]
fn link_labels_and_fallbacks_escape_bidi_and_tabs() {
    let text = "[a\u{061c}\u{200f}\u{2066}\u{2069}\u{202a}\u{202c}\t](bad\u{061c}\u{200f})";
    assert_eq!(
        plain_links(text),
        "a\\u{61c}\\u{200f}\\u{2066}\\u{2069}\\u{202a}\\u{202c}\\t ↗ bad\\u{61c}\\u{200f}"
    );
    let marked = scan_links("[x](https://a/\u{061c})", MarkdownLinks::Rex);
    assert!(matches!(
        marked.destinations.as_slice(),
        [super::link::Destination::Visible]
    ));
    assert!(marked.text.contains("https://a/\\u{61c}"));
}

#[test]
fn rex_wraps_each_label_and_arrow_without_linking_padding() {
    use super::{render_text_block_with, RenderContext, Viewport};
    use crate::highlight::Highlighter;
    use crate::markdown::MarkdownTheme;
    use ralph_core::chunk::ParsedChunk;
    let highlighter = Highlighter::new();
    let theme = MarkdownTheme::default();
    for (text, visible) in [
        (
            "[日本語 emoji 📬 words](https://a)",
            "日本語 emoji 📬 words ↗",
        ),
        (
            "* [bold **words** here](https://a)",
            "* bold **words** here ↗",
        ),
        (
            "| a | b |\n|-|-|\n|[first long label](https://a)|[second label](https://b)|\n",
            "| a | b |\n|-|-|\n|first long label ↗|second label ↗|\n",
        ),
        (
            "[12345678901234567890](https://a) [fallback](relative)",
            "12345678901234567890 ↗ fallback ↗ relative",
        ),
    ] {
        let ctx = RenderContext::terminal(&highlighter)
            .with_viewport(Viewport::fixed(20, 24))
            .with_links(MarkdownLinks::Rex);
        let chunk = ParsedChunk::prose(text.to_string());
        let result = render_text_block_with(&ctx, &chunk, Some(&theme), &|_| None);
        assert!(result.contains("\x1b]8;id=ralph-"), "{result:?}");
        assert!(result.contains(";https://a\x1b\\"), "{result:?}");
        if text.contains("https://b") {
            assert!(result.contains(";https://b\x1b\\"), "{result:?}");
        }
        let baseline = ParsedChunk::prose(visible.to_string());
        let expected = render_text_block_with(&ctx, &baseline, Some(&theme), &|_| None);
        let clean =
            |s: &str| ralph_core::chat_cell_stream::Sanitizer::new(false).feed(s.as_bytes());
        assert_eq!(clean(&result), clean(&expected), "{result:?}");
        for line in result.lines() {
            assert!(line.matches(";https://a\x1b\\").count() <= 1, "{line:?}");
            assert_eq!(
                line.matches("\x1b]8;id=").count(),
                line.matches("\x1b]8;;\x1b\\").count(),
                "{line:?}"
            );
        }
        assert!(!result.contains("\x1b]8;id=ralph-https"));
    }
}

#[test]
fn rex_unstyled_links_wrap_and_close_at_line_boundaries() {
    use super::{render_text_block_with, RenderContext, Viewport};
    use crate::highlight::Highlighter;
    use ralph_core::chunk::ParsedChunk;
    let highlighter = Highlighter::new();
    let ctx = RenderContext::plain(&highlighter)
        .with_viewport(Viewport::fixed(8, 24))
        .with_links(MarkdownLinks::Rex);
    let chunk = ParsedChunk::prose("[long linked label](https://a)".to_string());
    let result = render_text_block_with(&ctx, &chunk, None, &|_| None);
    assert!(result.lines().count() > 1, "{result:?}");
    for line in result.lines() {
        assert_eq!(
            line.matches("\x1b]8;id=").count(),
            line.matches("\x1b]8;;\x1b\\").count(),
            "{line:?}"
        );
    }
    assert!(!result.contains("\x1b["));
}
