use super::BlockCutter;
use crate::chunk::{split_lines_preserve_trailing, ChunkType, ParsedChunk, StreamingChunkBuffer};
use crate::directive::split_text_around_directives;

const CASES: &[&str] = &[
    "One.\n\n¦Two.\n\n¦Three.",
    "One.\n\n\n\n¦Two.\n",
    "One.\n  \n¦Two.\n",
    "One.\r\n\r\n¦Two.\r\n",
    "Before.\n¦\n```rust\na\n\nb\n```\n¦\nAfter.\n",
    "Before:¦\n```sh\nls\n```\n¦After.\n",
    "Before:¦\r\n```sh\r\nls\r\n```\r\n¦After.\r\n",
    "`a` b.\n\n¦`c` d.\n",
    "# T\n\n¦1. one\n\n¦   more\n\n¦2. two\n",
    "A\n\n¦| a | b |\n|--|--|\n| 1 | 2 |\n\n¦B",
    "Hi.\n\n¦<ralph-comment to=\"u\">a\n\nb</ralph-comment>\n\n¦Bye.",
    "<ralph-x to=\"u\">a\n\nb",
    "```\na\n\nb",
    "é🙂 x.\n\n¦ñ",
    "",
    "\n\n",
    "A\n\n¦<ralph-x to=\"u\">b\n\nc</ralph-x>\n\n¦D",
    "<ralph-ask to=\"u\">a\n\nb¦\n```\nc\n```\n¦d\n\n¦e",
    "<ralph-ask\n\n¦to be\n\n¦End.",
    "<ralph-ask to=\"a\n\n¦b\" c\n\n¦End.",
    "<ralph-ask to=\"a\n\n¦b¦\n```\nc\n```\n¦",
    "<ralph-a to=\"\n\n¦<ralph-ask to=\"u\">b\n\nc</ralph-ask>\n\n¦D",
    "```a\n1\n```\n¦\n\n```b\n2\n```\n¦",
];

fn cut(deltas: &[&str]) -> (Vec<String>, Option<String>) {
    let mut cutter = BlockCutter::default();
    let pieces = deltas.iter().flat_map(|delta| cutter.push(delta)).collect();
    (pieces, cutter.finish())
}

fn expected(marked: &str) -> (Vec<String>, Option<String>) {
    let mut pieces: Vec<String> = marked.split('¦').map(String::from).collect();
    let tail = pieces.pop().filter(|tail| !tail.is_empty());
    (pieces, tail)
}

fn check_steps(steps: &[(&str, &[&str])], tail: Option<&str>) {
    let mut cutter = BlockCutter::default();
    for (delta, pieces) in steps {
        assert_eq!(cutter.push(delta), *pieces, "after {delta:?}");
    }
    assert_eq!(cutter.finish().as_deref(), tail);
}

#[test]
fn every_listed_text_is_cut_where_marked() {
    for marked in CASES {
        let text = marked.replace('¦', "");
        assert_eq!(cut(&[&text]), expected(marked), "{marked:?}");
    }
}

#[test]
fn pieces_and_tail_join_to_the_input() {
    for marked in CASES {
        let text = marked.replace('¦', "");
        let (pieces, tail) = cut(&[&text]);
        assert_eq!(pieces.concat() + &tail.unwrap_or_default(), text);
    }
}

#[test]
fn every_division_into_deltas_gives_the_same_pieces() {
    for marked in CASES {
        let text = marked.replace('¦', "");
        let want = expected(marked);
        let chars: Vec<String> = text.chars().map(String::from).collect();
        let chars: Vec<&str> = chars.iter().map(String::as_str).collect();
        assert_eq!(cut(&chars), want, "one character at a time: {marked:?}");
        let ends: Vec<usize> = (0..=text.len())
            .filter(|end| text.is_char_boundary(*end))
            .collect();
        for (index, &first) in ends.iter().enumerate() {
            assert_eq!(cut(&[&text[..first], &text[first..]]), want, "{marked:?}");
            for &second in &ends[index..] {
                let deltas = [&text[..first], &text[first..second], &text[second..]];
                assert_eq!(cut(&deltas), want, "{deltas:?}");
            }
        }
    }
}

#[test]
fn a_line_without_its_newline_is_held() {
    check_steps(&[("One", &[]), (" more", &[])], Some("One more"));
}

#[test]
fn lines_with_no_blank_line_between_them_are_one_block() {
    check_steps(&[("- a\n", &[]), ("- b\n", &[])], Some("- a\n- b\n"));
}

#[test]
fn blank_lines_are_held_until_text_follows() {
    let steps: &[(&str, &[&str])] = &[("One.\n\n", &[]), ("\n", &[]), ("T", &["One.\n\n\n"])];
    check_steps(steps, Some("T"));
}

#[test]
fn an_indented_line_after_a_blank_line_starts_a_piece_at_its_indentation() {
    check_steps(&[("One.\n\n  ", &[]), ("T", &["One.\n\n"])], Some("  T"));
}

#[test]
fn a_line_that_may_become_a_fence_is_held() {
    check_steps(&[("One.\n\n``", &[]), ("x", &["One.\n\n"])], Some("``x"));
    check_steps(&[("One.\n\n``", &[]), ("`", &["One.\n"])], Some("\n```"));
}

#[test]
fn a_fence_is_one_piece_with_the_newline_before_it() {
    let steps: &[(&str, &[&str])] = &[
        ("One.\n", &[]),
        ("```sh", &["One."]),
        ("\na\n\nb\n", &[]),
        ("```", &[]),
        ("\n", &["\n```sh\na\n\nb\n```\n"]),
    ];
    check_steps(steps, None);
}

#[test]
fn backticks_with_a_language_do_not_close_a_fence() {
    let steps: &[(&str, &[&str])] = &[("```\n```sh\n", &[]), ("```\n", &["```\n```sh\n```\n"])];
    check_steps(steps, None);
}

#[test]
fn a_directive_is_not_cut_before_its_close_tag() {
    for verb in ["ask", "unknown"] {
        let open = format!("<ralph-{verb} to=\"u\">a\n\nb\n\nc");
        let close = format!("</ralph-{verb}>\n\n");
        let whole = format!("{open}{close}");
        check_steps(&[(&open, &[]), (&close, &[]), ("d", &[&whole])], Some("d"));
    }
}

#[test]
fn text_that_may_become_an_open_tag_is_held_until_it_cannot() {
    let steps: &[(&str, &[&str])] = &[("<ralph-ask\n\nt", &[]), ("h", &["<ralph-ask\n\n"])];
    check_steps(steps, Some("th"));
}

#[test]
fn a_fence_line_ends_an_open_directive() {
    let steps: &[(&str, &[&str])] = &[
        ("<ralph-ask to=\"u\">a\n\nb\n", &[]),
        ("```", &["<ralph-ask to=\"u\">a\n\nb"]),
    ];
    check_steps(steps, Some("\n```"));
}

#[test]
fn whitespace_alone_goes_with_the_next_piece() {
    check_steps(
        &[("\n\nOne.\n\n", &[]), ("T", &["\n\nOne.\n\n"])],
        Some("T"),
    );
    check_steps(&[("\n\n```\n", &[]), ("```\n", &["\n\n```\n```\n"])], None);
}

#[test]
fn finish_returns_everything_still_held() {
    for text in ["One.\n\n", "```\na\n\nb", "<ralph-ask to=\"u\">a\n\nb"] {
        check_steps(&[(text, &[])], Some(text));
    }
}

fn special_chunks(text: &str) -> Vec<ParsedChunk> {
    let mut buffer = StreamingChunkBuffer::with_prose_threshold(usize::MAX);
    let mut chunks: Vec<ParsedChunk> = split_lines_preserve_trailing(text)
        .flat_map(|line| buffer.process_line(line))
        .collect();
    chunks.extend(buffer.finish());
    chunks
        .into_iter()
        .flat_map(|chunk| match chunk.chunk_type {
            ChunkType::Prose => split_text_around_directives(&chunk.content),
            _ => vec![chunk],
        })
        .filter(|chunk| chunk.chunk_type != ChunkType::Prose)
        .collect()
}

#[test]
fn every_order_of_tokens_keeps_code_and_directives_whole() {
    const TOKENS: [&str; 8] = [
        "a",
        "\n",
        "\n\n",
        "```",
        "<ralph-ask to=\"u\">",
        "</ralph-ask>",
        "<ralph-x to=\"",
        "\">",
    ];
    for order in 0..TOKENS.len().pow(5) {
        let text: String = (0..5)
            .map(|place| TOKENS[order / TOKENS.len().pow(place) % TOKENS.len()])
            .collect();
        let (mut pieces, tail) = cut(&[&text]);
        pieces.extend(tail);
        assert_eq!(pieces.concat(), text);
        let from_pieces: Vec<ParsedChunk> = pieces
            .iter()
            .flat_map(|piece| special_chunks(piece))
            .collect();
        assert_eq!(from_pieces, special_chunks(&text), "{text:?}");
    }
}
