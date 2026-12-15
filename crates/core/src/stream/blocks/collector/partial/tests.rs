use std::path::Path;

use serde_json::json;

use super::super::{Files, LiveOutput, OutputBlock, StreamCollector, VerboseToolsConfig};
use crate::chat_thinking::Thought;
use crate::chunk::ChunkType;
use crate::stream::blocks::{extract_response_text, ImageFile, StreamProcessorResult};

struct NoFiles;

impl Files for NoFiles {
    fn read_text(&self, _: &Path) -> Option<String> {
        None
    }

    fn exists(&self, _: &Path) -> bool {
        false
    }

    fn image(&self, path: &str) -> ImageFile {
        ImageFile {
            path: path.into(),
            shown: path.into(),
            bytes: None,
        }
    }
}

fn event(event: serde_json::Value) -> String {
    json!({"type": "stream_event", "event": event, "parent_tool_use_id": null}).to_string()
}

fn start(id: &str) -> String {
    event(json!({"type": "message_start", "message": {"id": id, "content": []}}))
}

fn delta_of(delta: serde_json::Value) -> String {
    event(json!({"type": "content_block_delta", "index": 0, "delta": delta}))
}

fn delta(text: &str) -> String {
    delta_of(json!({"type": "text_delta", "text": text}))
}

fn stops() -> [String; 3] {
    [
        event(json!({"type": "content_block_stop", "index": 0})),
        event(json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}})),
        event(json!({"type": "message_stop"})),
    ]
}

fn assistant(id: &str, content: serde_json::Value) -> String {
    json!({"type": "assistant", "message": {"id": id, "content": [content]}}).to_string()
}

fn said(id: &str, text: &str) -> String {
    assistant(id, json!({"type": "text", "text": text}))
}

fn read(id: &str) -> String {
    let input = json!({"file_path": "a.rs"});
    assistant(
        id,
        json!({"type": "tool_use", "id": "t1", "name": "Read", "input": input}),
    )
}

fn thought(id: &str) -> String {
    assistant(id, json!({"type": "thinking", "thinking": "hm"}))
}

fn describe(output: LiveOutput) -> Vec<String> {
    let blocks = match output {
        LiveOutput::Blocks(blocks) => blocks,
        LiveOutput::Thinking(Thought::Chunk(_)) => return vec!["<thought>".into()],
        LiveOutput::Thinking(Thought::End) => return Vec::new(),
    };
    assert!(!blocks.is_empty());
    blocks
        .into_iter()
        .map(|block| match block {
            OutputBlock::Separator => "<separator>".into(),
            OutputBlock::ToolInvocation(_) => "<tool>".into(),
            OutputBlock::Text(text) => match text.chunk.chunk_type {
                ChunkType::Prose => {
                    let images = text.images.iter();
                    let images = images.map(|image| format!("<image {}>", image.path));
                    text.chunk.content + &images.collect::<String>()
                }
                kind => format!("{kind:?} {}", text.chunk.content),
            },
            other => format!("{other:?}"),
        })
        .collect()
}

struct Run(StreamCollector);

impl Run {
    fn new() -> Self {
        Self(StreamCollector::new(true, VerboseToolsConfig::default()))
    }

    fn see(&mut self, line: &str) -> Vec<String> {
        self.0
            .process_live_line(line, &NoFiles)
            .into_iter()
            .flat_map(describe)
            .collect()
    }

    fn see_all(&mut self, lines: &[String]) -> Vec<String> {
        lines.iter().flat_map(|line| self.see(line)).collect()
    }

    fn end(self) -> (Vec<String>, StreamProcessorResult) {
        let (blocks, result) = self.0.finish(&NoFiles);
        let shown = if blocks.is_empty() {
            Vec::new()
        } else {
            describe(LiveOutput::Blocks(blocks))
        };
        (shown, result)
    }
}

const NOTHING: [&str; 0] = [];

#[test]
fn a_finished_paragraph_shows_before_the_assistant_line() {
    let mut run = Run::new();
    assert_eq!(run.see(&start("m1")), NOTHING);
    assert_eq!(run.see(&delta("One.\n")), NOTHING);
    assert_eq!(run.see(&delta("\nT")), ["One.\n\n"]);
    assert_eq!(run.see(&delta("wo.")), NOTHING);
}

#[test]
fn the_assistant_line_shows_only_the_text_not_yet_shown() {
    let mut run = Run::new();
    let deltas = [start("m1"), delta("One.\n\nTwo.\n\nThr")];
    assert_eq!(run.see_all(&deltas), ["One.\n\n", "Two.\n\n"]);
    let whole = said("m1", "One.\n\nTwo.\n\nThree.");
    assert_eq!(run.see(&whole), ["Three."]);
    assert_eq!(run.see_all(&stops()), NOTHING);
    let (shown, result) = run.end();
    assert_eq!(shown, NOTHING);
    assert_eq!(
        extract_response_text(&result.output_blocks).as_deref(),
        Some("One.\n\nTwo.\n\nThree.")
    );
}

#[test]
fn text_with_no_assistant_line_shows_its_tail_at_the_end() {
    let mut run = Run::new();
    run.see_all(&[start("m1"), delta("One.\n\nTw")]);
    assert_eq!(run.end().0, ["Tw"]);
}

#[test]
fn each_text_block_of_a_message_is_confirmed_by_its_own_line() {
    let mut run = Run::new();
    run.see_all(&[start("m1"), delta("One.\n\nTwo.")]);
    assert_eq!(run.see(&said("m1", "One.\n\nTwo.")), ["Two."]);
    assert_eq!(run.see(&delta("Three.\n\nF")), ["Three.\n\n"]);
    assert_eq!(run.see(&said("m1", "Three.\n\nFour.")), ["Four."]);
    assert_eq!(run.end().0, NOTHING);
}

#[test]
fn text_with_no_deltas_before_it_shows_whole_on_its_assistant_line() {
    let mut run = Run::new();
    run.see_all(&[start("m1"), delta("One."), said("m1", "One.")]);
    assert_eq!(
        run.see(&said("m2", "Two.\n\nThree.")),
        ["<separator>", "Two.\n\nThree."]
    );
    assert_eq!(run.end().0, NOTHING);
}

#[test]
fn other_stream_lines_show_nothing_and_are_not_parse_errors() {
    let mut run = Run::new();
    run.see(&start("m1"));
    let others = [
        delta_of(json!({"type": "thinking_delta", "thinking": "a\n\nb"})),
        delta_of(json!({"type": "input_json_delta", "partial_json": "a\n\nb"})),
        delta_of(json!({"type": "signature_delta", "signature": "a\n\nb"})),
        event(json!({"type": "ping"})),
        json!({"type": "stream_event"}).to_string(),
    ];
    assert_eq!(run.see_all(&others), NOTHING);
    assert_eq!(run.see_all(&stops()), NOTHING);
    assert!(run.0.parse_errors().is_empty());
    assert!(run.0.events.is_empty());
}

#[test]
fn a_subagent_stream_line_shows_nothing_and_starts_nothing() {
    let mut nested: serde_json::Value =
        serde_json::from_str(&delta("One.\n\nTwo.")).expect("a JSON line");
    nested["parent_tool_use_id"] = json!("t1");
    let mut run = Run::new();
    assert_eq!(run.see(&nested.to_string()), NOTHING);
    assert!(run.0.parse_errors().is_empty());
    assert_eq!(run.see(&said("m1", "Three.")), NOTHING);
    assert_eq!(run.end().0, ["Three."]);
}

#[test]
fn a_tool_call_and_a_thought_show_as_before() {
    let mut run = Run::new();
    run.see(&start("m1"));
    assert_eq!(run.see(&thought("m1")), ["<thought>"]);
    run.see(&delta("One.\n\nT"));
    assert_eq!(run.see(&said("m1", "One.\n\nTwo.")), ["Two."]);
    assert_eq!(run.see(&read("m1")), ["<tool>"]);
    assert_eq!(run.end().0, NOTHING);
}

#[test]
fn the_separator_shows_once_before_the_first_block_of_the_next_message() {
    let mut run = Run::new();
    run.see_all(&[start("m1"), delta("One."), said("m1", "One.")]);
    assert_eq!(run.see(&start("m2")), NOTHING);
    let shown = run.see(&delta("Two.\n\nThree.\n\nF"));
    assert_eq!(shown, ["<separator>", "Two.\n\n", "Three.\n\n"]);
    let shown = run.see(&said("m2", "Two.\n\nThree.\n\nFour."));
    assert_eq!(shown, ["Four."]);
    assert_eq!(
        run.see_all(&[start("m3"), read("m3")]),
        ["<separator>", "<tool>"]
    );
}

#[test]
fn text_held_before_the_first_delta_shows_first_and_once() {
    let mut run = Run::new();
    assert_eq!(run.see(&said("m1", "One.")), NOTHING);
    assert_eq!(run.see(&start("m2")), ["One."]);
    assert_eq!(run.see(&delta("Two.\n\nT")), ["<separator>", "Two.\n\n"]);
    assert_eq!(run.see(&said("m2", "Two.\n\nThree.")), ["Three."]);
    assert_eq!(run.end().0, NOTHING);
}

#[test]
fn code_directives_and_images_in_a_delta_become_their_own_blocks() {
    let mut run = Run::new();
    let text = "A:\n```sh\nls\n```\n<ralph-ask to=\"u\">q</ralph-ask>\n\n![p](a.png)\n\nB";
    run.see(&start("m1"));
    let shown = run.see(&delta(text));
    let special: Vec<&String> = shown
        .iter()
        .filter(|part| part.starts_with("Code") || part.starts_with("Directive"))
        .collect();
    assert_eq!(special.len(), 2, "{shown:?}");
    assert_eq!(
        shown.last().map(String::as_str),
        Some("![p](a.png)\n\n<image a.png>")
    );
    assert_eq!(run.see(&said("m1", text)), ["B"]);
}

fn conversations() -> Vec<Vec<String>> {
    let [block_stop, message_delta, message_stop] = stops();
    let ends = [message_delta, message_stop];
    let result = |error: bool| json!({"type": "result", "is_error": error}).to_string();
    let two = "One.\n\n```sh\na\n\nb\n```\nTwo <ralph-ask to=\"u\">a\n\nb</ralph-ask>.";
    vec![
        [
            vec![start("m1"), thought("m1"), delta("One.\n\n```sh\na\n")],
            vec![delta("\nb\n```\nTwo"), said("m1", two), block_stop.clone()],
            vec![read("m1")],
            ends.to_vec(),
            vec![start("m2"), delta("End.\n\nN"), said("m2", "End.\n\nNow.")],
            ends.to_vec(),
            vec![result(false)],
        ]
        .concat(),
        [
            vec![said("m1", "Held.\n"), start("m2"), delta("One.\n\nTw")],
            vec![block_stop.clone(), start("m3"), delta("Other.\n\nT")],
            vec![said("m3", "Other.\n\nText."), said("m3", " More.")],
            vec![block_stop, result(false)],
        ]
        .concat(),
        vec![start("m1"), delta("One.\n\nTwo"), result(true)],
    ]
}

fn without_deltas(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .filter(|line| !line.contains("stream_event"))
        .cloned()
        .collect()
}

#[test]
fn stored_text_is_the_same_with_and_without_deltas() {
    for lines in conversations() {
        let mut with = Run::new();
        with.see_all(&lines);
        let mut without = Run::new();
        without.see_all(&without_deltas(&lines));
        assert_eq!(with.0.events, without.0.events);
        let (with, without) = (with.end().1, without.end().1);
        assert_eq!(with.output_blocks, without.output_blocks);
        assert_eq!(with.chunks, without.chunks);
        assert_eq!(with.unreadable_lines, without.unreadable_lines);
    }
}

#[test]
fn a_run_without_deltas_shows_the_same_blocks_as_before() {
    let mut run = Run::new();
    assert_eq!(run.see(&said("m1", "One.\n\nTwo.")), NOTHING);
    assert_eq!(run.see(&read("m1")), ["One.\n\nTwo.", "<tool>"]);
    assert_eq!(run.see(&said("m2", "Three.\n")), ["<separator>"]);
    assert_eq!(run.see(&thought("m2")), ["Three.\n", "<thought>"]);
    assert_eq!(run.see(&said("m2", "Four.")), NOTHING);
    assert_eq!(run.end().0, ["Four."]);
}
