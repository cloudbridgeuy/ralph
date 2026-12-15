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
