use super::*;
use crate::frame::{display_width, strip_ansi};
use crate::stream_processor::StreamProcessor;
use ralph_core::stream::blocks::{
    extract_response_text, ChatCall, StreamCollector, VerboseToolsConfig,
};
use ralph_core::worker::{AgyEvent, AgyStream};
use ralph_server::chat::serve_proto::{encode_frame, turn_frame};
use ralph_server::disk_files::DiskFiles;
use serde_json::json;

fn collect(agy: bool, show: bool, verbose: VerboseToolsConfig) -> Vec<OutputBlock> {
    let mut collector = StreamCollector::new(show, verbose);
    let mut blocks = Vec::new();
    let warning = format!(
        "Closed worker w2: start {} Warning: tail\u{1b}",
        "界".repeat(260)
    );
    if agy {
        let mut stream = AgyStream::default();
        for update in [
            json!({"sessionUpdate":"tool_call","toolCallId":"a","name":"mcp_ralph-chat_spawn_worker","rawInput":{"id":"w1","task":"first task"}}),
            json!({"sessionUpdate":"tool_call","toolCallId":"b","name":"mcp_ralph-chat_close_worker","rawInput":{"id":"w2","abandon":true}}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"b","status":"in_progress","rawOutput":{"output":warning,"isError":true}}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"b","status":"completed"}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"a","status":"completed","rawOutput":{"output":"Worker w1 started in /repo."}}),
        ] {
            for event in stream.events(&AgyEvent::Update(&update)) {
                blocks.extend(collector.process_event(event, &DiskFiles));
            }
        }
    } else {
        for line in [
            json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":"mcp__ralph-chat__spawn_worker","input":{"id":"w1","task":"first task"}}]}}),
            json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"b","name":"mcp__ralph-chat__close_worker","input":{"id":"w2","abandon":true}}]}}),
            json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"b","content":warning,"is_error":true}]}}),
            json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a","content":"Worker w1 started in /repo.","is_error":false}]}}),
        ] {
            blocks.extend(collector.process_line(&line.to_string(), &DiskFiles));
        }
    }
    blocks
}

#[test]
fn worker_views_match_through_serve() {
    for verbose in [VerboseToolsConfig::new(), VerboseToolsConfig::all()] {
        let claude = collect(false, true, verbose.clone());
        let agy = collect(true, true, verbose.clone());
        assert_eq!(claude, agy);
        assert_eq!(claude.len(), 4);
        assert!(extract_response_text(&claude).is_none());
        let wire = encode_frame(2, &turn_frame(TurnEvent::Blocks(claude.clone())));
        let ServerMsg::Turn { event } = decode_frame::<ServerMsg>(&wire).unwrap().body else {
            panic!("turn")
        };
        let TurnEvent::Blocks(remote) = remote_event(event.clone(), true) else {
            panic!("blocks")
        };
        assert_eq!(remote, claude);
        assert_eq!(remote_event(event, false), TurnEvent::Blocks(vec![]));
        assert!(collect(false, false, verbose.clone()).is_empty());
        assert!(collect(true, false, verbose.clone()).is_empty());
        for terminal in [false, true] {
            let processor =
                StreamProcessor::with_options_and_verbose(terminal, true, verbose.clone());
            for width in [32, 100] {
                let direct = processor.render_test_blocks(&claude, width);
                assert_eq!(direct, processor.render_test_blocks(&remote, width));
                let plain = strip_ansi(&direct);
                for part in [
                    "Spawn worker",
                    "[ABANDON]",
                    "ERR close worker w2",
                    "start",
                    "tail",
                    "…",
                    "OK worker w1 started",
                ] {
                    assert!(plain.contains(part), "{part:?}: {plain:?}");
                }
                for line in plain.lines() {
                    assert!(
                        display_width(line) <= if terminal { width as usize } else { 80 },
                        "{line:?}"
                    );
                }
                assert!(!plain.contains('\u{1b}'));
            }
        }
    }
}

#[test]
fn unrelated_worker_tools_keep_generic_blocks() {
    let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
    for name in [
        "mcp__other__spawn_worker",
        "mcp__ralph-chat__reply",
        "mcp__other__workers",
    ] {
        let line = json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":name,"input":{"id":"w1","task":"task"}}]}});
        let blocks = collector.process_line(&line.to_string(), &DiskFiles);
        assert!(
            matches!(&blocks[0], OutputBlock::ToolInvocation(b) if matches!(b.variant, ToolInvocationVariant::Default { .. }))
        );
    }
    let line = json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":"mcp__ralph-chat__workers","input":{"id":"w1","task":"task"}}]}});
    let blocks = collector.process_line(&line.to_string(), &DiskFiles);
    assert!(
        matches!(&blocks[0], OutputBlock::ToolInvocation(b) if matches!(b.variant, ToolInvocationVariant::ChatTool { call: ChatCall::Workers { purpose: None } }))
    );
}
