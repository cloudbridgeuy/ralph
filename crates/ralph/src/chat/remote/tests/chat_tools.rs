use super::*;
use crate::frame::{display_width, strip_ansi};
use crate::stream_processor::StreamProcessor;
use ralph_core::stream::blocks::{extract_response_text, StreamCollector, VerboseToolsConfig};
use ralph_core::worker::{AgyEvent, AgyStream};
use ralph_server::chat::serve_proto::{encode_frame, turn_frame};
use ralph_server::disk_files::DiskFiles;
use serde_json::{json, Value};

fn collect(agy: bool, show: bool, verbose: VerboseToolsConfig) -> Vec<OutputBlock> {
    let calls = [
        (
            "a",
            "ralph-chat",
            "workers",
            json!({"toolSummary":"Review 状態\u{1b}"}),
            Some("A claude busy worker/A Reading · 5m ago"),
        ),
        (
            "b",
            "ralph-chat",
            "stage_add",
            json!({"kind":"followup","ref":"GUZ-1","text":"Check build"}),
            Some("s4 added"),
        ),
        (
            "c",
            "mcptools",
            "find_tools",
            json!({"task":"find issue","k":2}),
            None,
        ),
        ("d", "ralph-chat", "workers", json!({}), None),
        (
            "e",
            "ralph-chat",
            "stage_add",
            json!({"kind":"owed","text":"Pending"}),
            None,
        ),
    ];
    let mut collector = StreamCollector::new(show, verbose);
    let mut blocks = Vec::new();
    let mut stream = AgyStream::default();
    for (id, server, tool, input, output) in calls {
        if agy {
            let start = json!({"sessionUpdate":"tool_call","toolCallId":id,"name":format!("mcp_{server}_{tool}"),"rawInput":input});
            let mut pending =
                json!({"sessionUpdate":"tool_call_update","toolCallId":id,"status":"in_progress"});
            let done =
                json!({"sessionUpdate":"tool_call_update","toolCallId":id,"status":"completed"});
            if let Some(text) = output {
                pending["rawOutput"] =
                    json!({"content":[{"type":"text","text":text}],"isError":false});
            }
            for update in [start, pending, done] {
                for event in stream.events(&AgyEvent::Update(&update)) {
                    blocks.extend(collector.process_event(event, &DiskFiles));
                }
            }
        } else {
            let call = json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":id,"name":format!("mcp__{server}__{tool}"),"input":input}]}});
            let result = json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":id,"content":output,"is_error":false}]}});
            for line in [call, result] {
                blocks.extend(collector.process_line(&line.to_string(), &DiskFiles));
            }
        }
    }
    blocks
}

#[test]
fn chat_tools_match_after_turn_frame() {
    for verbose in [VerboseToolsConfig::new(), VerboseToolsConfig::all()] {
        let local = collect(false, true, verbose.clone());
        assert_eq!(local, collect(true, true, verbose.clone()));
        assert_eq!(local.len(), 10);
        assert!(extract_response_text(&local).is_none());
        let wire = encode_frame(2, &turn_frame(TurnEvent::Blocks(local.clone())));
        let ServerMsg::Turn { event } = decode_frame::<ServerMsg>(&wire).unwrap().body else {
            panic!("turn")
        };
        let TurnEvent::Blocks(remote) = remote_event(event.clone(), true) else {
            panic!("blocks")
        };
        assert_eq!(remote, local);
        assert_eq!(remote_event(event, false), TurnEvent::Blocks(vec![]));
        assert!(collect(false, false, verbose.clone()).is_empty());
        assert!(collect(true, false, verbose.clone()).is_empty());
        for terminal in [false, true] {
            let processor =
                StreamProcessor::with_options_and_verbose(terminal, true, verbose.clone());
            for width in [32, 100] {
                let shown = processor.render_test_blocks(&local, width);
                assert_eq!(shown, processor.render_test_blocks(&remote, width));
                let plain = strip_ansi(&shown);
                for text in [
                    "Workers",
                    "Stage followup",
                    "Find tools",
                    "OK Stage s4 added",
                    "OK Find tools",
                    "OK Workers",
                    "OK Stage add",
                    "OK 1 worker",
                    "busy",
                ] {
                    assert!(plain.contains(text), "{text}: {plain:?}");
                }
                assert!(!plain.contains('\u{1b}') && !plain.contains("(no output)"));
                for line in plain.lines() {
                    assert!(
                        display_width(line) <= if terminal { width as usize } else { 80 },
                        "{line:?}"
                    );
                }
            }
        }
    }
}

fn render(lines: &[Value]) -> String {
    render_width(lines, 32)
}

fn render_width(lines: &[Value], width: u16) -> String {
    let mut collector = StreamCollector::new(true, VerboseToolsConfig::all());
    let mut blocks = Vec::new();
    for line in lines {
        blocks.extend(collector.process_line(&line.to_string(), &DiskFiles));
    }
    let processor =
        StreamProcessor::with_options_and_verbose(true, true, VerboseToolsConfig::all());
    strip_ansi(&processor.render_test_blocks(&blocks, width))
}

fn call(name: &str, input: Value) -> Value {
    json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":format!("mcp__ralph-chat__{name}"),"input":input}]}})
}

fn result(content: &str) -> Value {
    json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a","content":content}]}})
}

#[test]
fn narrow_roster_keeps_state_and_more() {
    let text = "workerabcdefghijklmnop claude permission requests=r1,r2 worker/workerabcdefghijklmnop Long report text\nB codex idle worker/B -\nC claude busy worker/C ?\nD claude gone worker/D -";
    let shown = render(&[call("workers", json!({})), result(text)]);
    let row = shown
        .lines()
        .find(|line| line.contains("workerabcdef"))
        .unwrap();
    assert!(row.contains("permission"), "{shown:?}");
    assert!(shown.contains("requests=r1,r2"), "{shown:?}");
    assert!(shown.contains("… 1 more"), "{shown:?}");
    if let Some(report) = shown.find("Long report") {
        assert!(shown.find("requests=r1,r2").unwrap() < report, "{shown:?}");
    }
}

#[test]
fn narrow_stage_and_purpose_keep_priority() {
    let stage = render(&[call(
        "stage_add",
        json!({"kind":"followup","ref":"GUZ-123","text":"Check the build output"}),
    )]);
    assert!(
        stage.lines().any(|line| line.contains("Check the build")),
        "{stage:?}"
    );
    assert!(stage.lines().count() >= 2, "{stage:?}");
    let workers = render(&[call(
        "workers",
        json!({"toolSummary":"A long optional purpose that should be dropped"}),
    )]);
    assert!(
        workers.contains("Workers") && !workers.contains("optional purpose"),
        "{workers:?}"
    );
}

#[test]
fn long_detail_indicates_omitted_lines() {
    let shown = render(&[
        call("workers", json!({})),
        result("first line\nsecond line\nthird line"),
    ]);
    assert!(
        shown.contains("first line") && shown.contains("second line") && shown.contains('…'),
        "{shown:?}"
    );
    assert!(!shown.contains("third line"), "{shown:?}");
}

#[test]
fn hidden_result_and_text_reply_keep_their_semantics() {
    let mut collector = StreamCollector::new(true, VerboseToolsConfig::all());
    let mut blocks = Vec::new();
    for line in [
        call("workers", json!({})),
        json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a","content":[{"type":"tool_reference","tool_name":"x"}]}]}}),
        json!({"type":"assistant","message":{"content":[{"type":"text","text":"Reply text"}]}}),
    ] {
        blocks.extend(collector.process_line(&line.to_string(), &DiskFiles));
    }
    blocks.extend(collector.finish(&DiskFiles).0);
    assert_eq!(
        blocks
            .iter()
            .filter(|b| matches!(b, OutputBlock::ToolResult(_)))
            .count(),
        0
    );
    assert_eq!(
        extract_response_text(&blocks).as_deref(),
        Some("Reply text")
    );
}

#[test]
fn wide_long_values_keep_state_and_stage_text() {
    let id = "a".repeat(100);
    let roster = format!("{id} claude permission worker/{id} report");
    let shown = render_width(&[call("workers", json!({})), result(&roster)], 100);
    assert!(
        shown.contains("OK 1 worker") && shown.contains("permission"),
        "{shown:?}"
    );
    let stage = render_width(
        &[call(
            "stage_add",
            json!({"kind":"owed","ref":"r".repeat(100),"text":"Visible text"}),
        )],
        100,
    );
    assert!(
        stage.lines().count() >= 2 && stage.contains("Visible text"),
        "{stage:?}"
    );
}

#[test]
fn long_second_detail_has_one_ellipsis() {
    let detail = format!("first\n{}\nthird", "x".repeat(200));
    let shown = render_width(&[call("workers", json!({})), result(&detail)], 100);
    let second = shown.lines().find(|line| line.contains("xxx")).unwrap();
    assert_eq!(second.matches('…').count(), 1, "{shown:?}");
}
