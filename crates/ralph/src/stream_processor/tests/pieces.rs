use crate::highlight::ThemeConfig;
use crate::stream_processor::BlockRenderer;
use ralph_core::program_status::MarkdownLinks;
use ralph_core::stream::blocks::{StreamCollector, VerboseToolsConfig};
use ralph_server::disk_files::DiskFiles;
use serde_json::json;

const DOCS: &[&str] = &[
    "One para.\n\nTwo para.\n\nThree.\n",
    "One para.\n\nTwo para.",
    "One.\n\n\nTwo.\n",
    "## Head\n\nText here.\n\n### Next\nText right below.\n",
    "Title\n=====\n\nSub\n---\n\nText.\n",
    "Intro.\n\n| a | bbbb |\n|---|---|\n| one | 2 |\n| longer cell | 3 |\n\nAfter.\n",
    "| not | table\nplain text\n\nEnd.\n",
    "Intro:\n| a | b |\n|---|---|\n| 1 | 2 |\nafter\n",
    "| a | b |\n|---|---|\n| 1 | 2 |\n\n| ccccc | d |\n|---|---|\n| 1 | 2 |\n",
    "- one\n- two\n  - nested\n- three\n\nAfter.\n",
    "- one\n\n- two\n\n  second para\n\n  - nested\n\n- three\n\nAfter.\n",
    "1. one\n\n2. two\n\n   more\n\n3. three\n\nAfter.\n",
    "1. one\n\n1. two\n\n1. three\n",
    "> a\n> b\n\n> c\n\nAfter.\n",
    "One.\n\n---\n\nTwo.\n",
    "Before.\n\n```rust\nfn a() {}\n\nfn b() {}\n```\n\nAfter.\n",
    "Before:\n```rust\nfn a() {}\n```\nAfter.\n",
    "1. step\n\n   ```sh\n   ls\n   ```\n\n2. next\n",
    "See:\n\n```spec\n{\"root\":\"a\",\"elements\":{\"a\":{\"type\":\"Text\",\"props\":{\"text\":\"hi\"},\"children\":[]}}}\n```\n\nDone.\n",
    "Text.\n\n    let a = 1;\n\n    let b = 2;\n\nEnd.\n",
    "See [the doc][d] now.\n\nMore.\n\n[d]: https://example.com/x\n",
    "See [doc](https://example.com/x) now.\n\nMore [two](https://example.com/y).\n",
    "This is **bold\nover lines** ok.\n\nEnd.\n",
    "A `span\n\nstill` text.\n\nEnd.\n",
    "Hi.\n\n<ralph-comment to=\"user\">first\n\nsecond</ralph-comment>\n\nBye.\n",
    "Use ``` here ok.\n\nEnd.\n",
    "~~~\na\n\nb\n~~~\n\nEnd.\n",
    "<details>\n\nBody.\n\n</details>\n\nEnd.\n",
    "One.\r\n\r\nTwo.\r\n",
    "One.\n  \nTwo.\n",
    "Look:\n\n```diff\n-a\n+b\n```\n\nEnd.\n",
    "word word word word word word word word word word word word word word word word word word word word word word word word word.\n\nEnd.\n",
    "Before.\n\n```rust\nfn a() {}\n\nfn b() {}\n```\n\nAfter.\n\nMore.\n",
    "Before:\n```sh\nls\n```\nAfter.\n",
    "Before.\n\n\n```\nx\n```\n\n\nAfter.\n",
    "```a\n1\n```\n\n```b\n2\n```\nEnd.\n",
    "# T\n\n1. one\n\n   more\n\n2. two\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n> q\n\nEnd.",
    "[[Done]] one.\n\n[[Warning careful]] two +3 -2.\n\n- [[Next go]] x\n",
    "See [doc](https://example.com/x).\n\nMore [two](https://example.com/y).\n",
    "One.\n\n\n\nTwo.\n",
];

const LONE_BACKTICKS: &str = "A ` tick.\n\nSee [x](https://example.com).\n\nB ` tick.\n";

const MODES: [(bool, MarkdownLinks); 3] = [
    (true, MarkdownLinks::Visible),
    (true, MarkdownLinks::Rex),
    (false, MarkdownLinks::Visible),
];

fn render(text: &str, deltas: &[String], (tty, links): (bool, MarkdownLinks)) -> String {
    let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
    let mut renderer = BlockRenderer::new(Some(ThemeConfig::default()), tty)
        .unwrap()
        .with_links(links);
    let mut screen = String::new();
    for delta in deltas {
        let delta = json!({"type": "text_delta", "text": delta});
        let event = json!({"type": "content_block_delta", "delta": delta});
        let line = json!({"type": "stream_event", "event": event}).to_string();
        screen += &renderer.render(&collector.process_line(&line, &DiskFiles));
    }
    let content = json!([{"type": "text", "text": text}]);
    let line = json!({"type": "assistant", "message": {"id": "m", "content": content}});
    screen += &renderer.render(&collector.process_line(&line.to_string(), &DiskFiles));
    screen + &renderer.render(&collector.finish(&DiskFiles).0)
}

fn without_link_counters(screen: &str) -> String {
    let mut parts = screen.split("id=ralph-");
    let mut clean = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let (id, rest) = part.split_once(';').unwrap();
        let (hash, _) = id.split_once('-').unwrap();
        clean += &format!("id=ralph-{hash};{rest}");
    }
    clean
}

fn per_character(text: &str) -> Vec<String> {
    text.chars().map(String::from).collect()
}

#[test]
fn pieces_render_the_same_bytes_as_the_whole_text() {
    for text in DOCS {
        for mode in MODES {
            let whole = without_link_counters(&render(text, &[], mode));
            for deltas in [per_character(text), vec![text.to_string()]] {
                let pieces = without_link_counters(&render(text, &deltas, mode));
                assert_eq!(pieces, whole, "{text:?} {mode:?}");
            }
        }
    }
}

#[test]
fn a_link_between_two_lone_backticks_shows_as_a_link_in_pieces() {
    let mode = (false, MarkdownLinks::Visible);
    let whole = render(LONE_BACKTICKS, &[], mode);
    assert!(whole.contains("[x](https://example.com)"));
    let pieces = render(LONE_BACKTICKS, &per_character(LONE_BACKTICKS), mode);
    assert!(pieces.contains("x ↗ https://example.com"), "{pieces:?}");
}
