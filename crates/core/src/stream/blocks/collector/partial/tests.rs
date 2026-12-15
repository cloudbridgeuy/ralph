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
        LiveOutput::Restarted => return vec!["<restarted>".into()],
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
        self.end_as(false)
    }

    fn end_as(self, failed: bool) -> (Vec<String>, StreamProcessorResult) {
        let (output, result) = self.0.finish_live(failed, &NoFiles);
        (output.into_iter().flat_map(describe).collect(), result)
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
        ["<separator>", "Two.\n\n", "Three."]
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

fn dropped(text: &str) -> Run {
    let mut run = Run::new();
    run.see_all(&[start("m1"), delta(text)]);
    run.see_all(&stops());
    run
}

#[test]
fn a_restart_with_the_same_text_shows_nothing_twice() {
    let mut run = dropped("One.\n\nTwo.\n\nThr");
    assert_eq!(run.see(&start("m2")), NOTHING);
    assert_eq!(run.see(&delta("One.\n\nTwo.\n\nThree.")), NOTHING);
    assert_eq!(run.see(&delta("\n\nF")), ["Three.\n\n"]);
    let whole = "One.\n\nTwo.\n\nThree.\n\nFour.";
    assert_eq!(run.see(&said("m2", whole)), ["Four."]);
    let (shown, result) = run.end();
    assert_eq!(shown, NOTHING);
    assert_eq!(
        extract_response_text(&result.output_blocks).as_deref(),
        Some(whole)
    );
}

#[test]
fn a_restart_with_other_text_warns_and_shows_the_new_reply() {
    let mut run = dropped("One.\n\nTwo.\n\nThr");
    run.see(&start("m2"));
    assert_eq!(run.see(&delta("One.\n\nNew")), NOTHING);
    assert_eq!(
        run.see(&delta(" text.\n\nE")),
        ["<restarted>", "One.\n\n", "New text.\n\n"]
    );
    let whole = said("m2", "One.\n\nNew text.\n\nEnd.");
    assert_eq!(run.see(&whole), ["End."]);
}

#[test]
fn a_restart_with_shorter_text_warns_and_shows_the_new_reply() {
    let mut run = dropped("One.\n\nTwo.\n\nThr");
    assert_eq!(run.see_all(&[start("m2"), delta("One.")]), NOTHING);
    assert_eq!(run.see(&said("m2", "One.")), ["<restarted>", "One."]);
}

#[test]
fn a_restart_without_deltas_compares_the_whole_reply() {
    let mut run = dropped("One.\n\nTw");
    assert_eq!(run.see(&said("m2", "One.\n\nTwo.")), ["Two."]);
    let mut run = dropped("One:\n```\na");
    assert_eq!(
        run.see(&said("m2", "One: more")),
        ["<restarted>", "One: more"]
    );
}

#[test]
fn an_assistant_line_with_other_text_warns_and_shows_all_of_it() {
    let mut run = Run::new();
    run.see_all(&[start("m1"), delta("One.\n\nTw")]);
    assert_eq!(run.see(&said("m1", "Other.")), ["<restarted>", "Other."]);
}

#[test]
fn a_restarted_reply_uses_the_separator_of_the_dead_one() {
    let mut run = Run::new();
    run.see_all(&[start("m1"), said("m1", "Zero."), start("m2")]);
    let shown = run.see(&delta("One.\n\nT"));
    assert_eq!(shown, ["<separator>", "One.\n\n"]);
    run.see(&start("m3"));
    let shown = run.see(&said("m3", "Other."));
    assert_eq!(shown, ["<restarted>", "Other."]);
    let mut first = dropped("On");
    first.see(&start("m2"));
    assert_eq!(first.see(&said("m2", "One.")), ["One."]);
}

#[test]
fn the_end_of_a_run_shows_a_repeated_tail_only_when_it_differs() {
    for (tail, shown) in [("Tw", vec![]), ("X", vec!["<restarted>", "One.\n\n", "X"])] {
        let mut run = dropped("One.\n\nTwo.\n\nThr");
        run.see_all(&[start("m2"), delta("One.\n\n"), delta(tail)]);
        assert_eq!(run.end().0, shown, "{tail:?}");
    }
}

#[test]
fn only_a_failed_run_keeps_unconfirmed_text_in_its_result() {
    for (failed, kept) in [(true, Some("One.\n\n\n\nTw")), (false, None)] {
        let mut run = Run::new();
        run.see_all(&[start("m1"), delta("One.\n\nTw")]);
        let (shown, result) = run.end_as(failed);
        assert_eq!(shown, ["Tw"]);
        assert_eq!(
            extract_response_text(&result.output_blocks).as_deref(),
            kept
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Move {
    DeltaA,
    DeltaB,
    Confirm,
    ConfirmOther,
    Stops,
    NewId,
    Tool,
}

const MOVES: [Move; 7] = [
    Move::DeltaA,
    Move::DeltaB,
    Move::Confirm,
    Move::ConfirmOther,
    Move::Stops,
    Move::NewId,
    Move::Tool,
];

const A: &str = "One.\n\nT";
const B: &str = "wo.\n\nEnd.\n\nM";

struct Screen {
    run: Run,
    stored: Run,
    message: usize,
    streamed: String,
    confirmed: String,
    valid: String,
    restarted: bool,
}

impl Screen {
    fn new() -> Self {
        let mut run = Run::new();
        run.see(&start("m0"));
        Self {
            run,
            stored: Run::new(),
            message: 0,
            streamed: String::new(),
            confirmed: String::new(),
            valid: String::new(),
            restarted: false,
        }
    }

    fn look(&mut self, shown: Vec<String>) {
        for part in shown {
            match part.as_str() {
                "<restarted>" => {
                    self.valid.truncate(self.confirmed.len());
                    self.restarted = true;
                }
                "<separator>" | "<tool>" => {}
                text => self.valid.push_str(text),
            }
        }
    }

    fn line(&mut self, line: &str) {
        let shown = self.run.see(line);
        self.look(shown);
        if !line.contains("stream_event") {
            self.stored.see(line);
        }
    }

    fn confirm(&mut self, text: &str) {
        self.line(&said(&format!("m{}", self.message), text));
        self.confirmed.push_str(text);
        self.streamed.clear();
        assert_eq!(self.valid, self.confirmed);
    }

    fn stream(&mut self, text: &str) {
        self.line(&delta(text));
        self.streamed.push_str(text);
    }

    fn play(&mut self, step: Move) {
        match step {
            Move::DeltaA => self.stream(A),
            Move::DeltaB => self.stream(B),
            Move::Confirm if self.streamed.is_empty() => self.confirm(&[A, B].concat()),
            Move::Confirm => self.confirm(&self.streamed.clone()),
            Move::ConfirmOther => self.confirm("Other.\n\nText."),
            Move::Stops => stops().iter().for_each(|line| self.line(line)),
            Move::NewId => {
                self.message += 1;
                self.streamed.clear();
                self.line(&start(&format!("m{}", self.message)));
            }
            Move::Tool => self.line(&read(&format!("m{}", self.message))),
        }
        assert!(self.valid.starts_with(&self.confirmed));
    }

    fn finish(mut self) {
        let run = std::mem::replace(&mut self.run, Run::new());
        let (shown, result) = run.end();
        self.look(shown);
        let unconfirmed = self.valid.strip_prefix(&self.confirmed);
        assert!(unconfirmed.is_some_and(|text| text.starts_with(&self.streamed)));
        assert_eq!(result.output_blocks, self.stored.end().1.output_blocks);
    }
}

#[test]
fn every_order_of_events_keeps_confirmed_text_once() {
    for length in 0..=5 {
        for order in 0..MOVES.len().pow(length) {
            let moves: Vec<Move> = (0..length)
                .map(|place| MOVES[order / MOVES.len().pow(place) % MOVES.len()])
                .collect();
            let mut screen = Screen::new();
            for step in &moves {
                screen.play(*step);
            }
            let may_restart = moves.contains(&Move::NewId) || moves.contains(&Move::ConfirmOther);
            assert!(may_restart || !screen.restarted, "{moves:?}");
            screen.finish();
        }
    }
}
