use ralph_core::stream::blocks::{OutputBlock, StreamCollector, VerboseToolsConfig};
use ralph_core::turn_event::TurnEvent;
use ralph_core::worker::{AgyEvent, AgyStream};
use ralph_server::chat::serve_proto::{decode_frame, encode_frame, turn_frame, ServerMsg};
use ralph_server::disk_files::DiskFiles;
use serde_json::json;

use super::super::frame::remote_blocks;
use crate::stream_processor::StreamProcessor;

fn collected(agy: bool, verbose: VerboseToolsConfig) -> Vec<OutputBlock> {
    let mut collector = StreamCollector::new(true, verbose);
    let mut stream = AgyStream::default();
    let mut blocks = Vec::new();
    let calls = [
        (
            "c1",
            "mcp_mcptools_call_tool",
            "mcp__mcptools__call_tool",
            json!({"name":"linear_issue_get", "allowWrites":true, "toolSummary":" Lookup ", "input":{"secret":"private"}}),
            "catalog output",
        ),
        (
            "c2",
            "run_command",
            "run_command",
            json!({"CommandLine":"echo shell\necho second"}),
            "shell output",
        ),
    ];
    for (id, acp_name, wire_name, input, output) in calls {
        if agy {
            for update in [
                json!({"sessionUpdate":"tool_call", "toolCallId":id, "name":acp_name, "title":"Run command", "kind":"other", "rawInput":input}),
                json!({"sessionUpdate":"tool_call_update", "toolCallId":id, "status":"completed", "rawOutput":{"output":output}}),
            ] {
                for event in stream.events(&AgyEvent::Update(&update)) {
                    blocks.extend(collector.process_event(event, &DiskFiles));
                }
            }
        } else {
            for line in [
                json!({"type":"assistant", "message":{"content":[{"type":"tool_use", "id":id, "name":wire_name, "input":input}]}}),
                json!({"type":"user", "message":{"content":[{"type":"tool_result", "tool_use_id":id, "content":output, "is_error":false}]}}),
            ] {
                blocks.extend(collector.process_line(&line.to_string(), &DiskFiles));
            }
        }
    }
    blocks
}

#[test]
fn catalog_and_shell_match_after_turn_frame() {
    for verbose in [VerboseToolsConfig::new(), VerboseToolsConfig::all()] {
        let agy = collected(true, verbose.clone());
        let claude = collected(false, verbose.clone());
        assert_eq!(agy, claude);
        let frame = turn_frame(TurnEvent::Blocks(agy.clone()));
        let line = encode_frame(1, &frame);
        let ServerMsg::Turn {
            event: TurnEvent::Blocks(decoded),
        } = decode_frame::<ServerMsg>(&line).unwrap().body
        else {
            panic!("expected blocks")
        };
        assert_eq!(agy, decoded);
        assert!(remote_blocks(decoded.clone(), false).is_empty());
        for highlight in [false, true] {
            let processor =
                StreamProcessor::with_options_and_verbose(highlight, true, verbose.clone());
            for width in [48, 100] {
                let local = processor.render_test_blocks(&agy, width);
                let remote =
                    processor.render_test_blocks(&remote_blocks(decoded.clone(), true), width);
                assert_eq!(local, remote);
                assert!(
                    local.contains("Call linear_issue_get") && local.contains("Shell"),
                    "{local}"
                );
                assert!(
                    local.contains("OK linear_issue_get")
                        && local.contains("[writes]")
                        && local.contains("Lookup"),
                    "{local}"
                );
                assert!(
                    local.contains("catalog output") && local.contains("shell output"),
                    "{local}"
                );
                assert!(!local.contains("[spend]") && !local.contains("private"));
            }
        }
    }
}

#[test]
fn catalog_preview_clips_and_neutralizes_control() {
    let mut blocks = collected(true, VerboseToolsConfig::new());
    let text = format!("bad\u{1b}{}\nsecond\nthird\nfourth", "x".repeat(220));
    if let OutputBlock::ToolResult(result) = &mut blocks[1] {
        if let ralph_core::stream::blocks::ToolResultVariant::CallTool(call) = &mut result.variant {
            call.content = Some(text);
        }
    }
    let processor = StreamProcessor::with_options(false, true);
    let rendered = processor.render_test_blocks(&blocks, 80);
    assert!(rendered.contains('…'));
    assert!(!rendered.contains('\u{1b}') && !rendered.contains("fourth"));
}
