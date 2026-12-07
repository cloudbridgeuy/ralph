use serde_json::{json, Value};

use crate::frame::{display_width, strip_ansi};
use crate::render::{RenderContext, Viewport};
use crate::stream_processor::render_block::render_block;
use crate::stream_processor::StreamProcessor;

const RECALL: &str = "#9250 · assistant · 2026-12-07 · a reconnecting client with an unanswered message and some more words that run past the edge\n#t7:0 · user · 2026-12-06 · idle redial, build C1-C3 red first\n#9120 · worker · 2026-12-06 · C3 idle redial committed at 186 lines\n#9119 · user · 2026-12-05 · redial\n(zoom <id> for the full text)";

fn call(id: &str, tool: &str, input: Value) -> Value {
    let name = format!("mcp__ralph-chat__{tool}");
    json!({"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":id,"name":name,"input":input}]}})
}

fn reply(id: &str, text: &str) -> Value {
    result(id, json!([{"type":"text","text":text}]), false)
}

fn result(id: &str, content: Value, is_error: bool) -> Value {
    json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":id,"content":content,"is_error":is_error}]}})
}

fn recall(id: &str, pattern: &str) -> Value {
    call(id, "recall", json!({"pattern":pattern}))
}

fn show(lines: &[Value], terminal: bool, columns: u16) -> String {
    show_with(
        StreamProcessor::with_options(terminal, true),
        lines,
        columns,
    )
}

fn show_with(mut processor: StreamProcessor, lines: &[Value], columns: u16) -> String {
    for line in lines {
        processor.process_line(&line.to_string());
    }
    let terminal = processor.renderer.is_highlighting_enabled();
    let ctx = RenderContext::new(&processor.renderer.code_highlighter, terminal)
        .with_tools(processor.renderer.tool_colors)
        .with_viewport(Viewport::fixed(columns, 24));
    let markdown = terminal.then_some(&processor.renderer.markdown);
    processor
        .output_blocks()
        .iter()
        .map(|block| render_block(&ctx, block, markdown))
        .collect()
}

#[test]
fn recall_shows_its_pattern_then_a_count_and_three_rows() {
    let lines = [recall("a", "reconnect|redial"), reply("a", RECALL)];
    assert_eq!(
        show(&lines, false, 80),
        "> Recall  /reconnect|redial/
    4 hits
    #9250  assistant  12-07  a reconnecting client with an unanswered message a…
    #t7:0  user       12-06  idle redial, build C1-C3 red first
    #9120  worker     12-06  C3 idle redial committed at 186 lines
    … 1 more
"
    );
}

#[test]
fn a_terminal_paints_ids_pink_details_dim_and_matches_bold() {
    let shown = show(&[recall("a", "redial"), reply("a", RECALL)], true, 80);
    assert!(strip_ansi(&shown).starts_with("● Recall  /redial/\n"));
    for part in [
        "\x1b[95m#t7:0  \x1b[0m",
        "\x1b[2muser       12-06  \x1b[0m",
        "\x1b[1mredial\x1b[0m",
    ] {
        assert!(shown.contains(part), "{part:?} in {shown:?}");
    }
}

#[test]
fn every_line_fits_a_narrow_terminal() {
    let shown = show(&[recall("a", "redial"), reply("a", RECALL)], true, 30);
    assert!(shown.contains("12-06"));
    for line in shown.lines() {
        assert!(display_width(line) <= 30, "{line:?}");
    }
}

#[test]
fn an_error_is_red_and_plain_text_without_a_terminal() {
    let lines = [
        recall("a", "("),
        result("a", json!("bad regex: (\n ^"), true),
    ];
    let error = "    Error: bad regex: ( ^\n";
    assert_eq!(show(&lines, false, 80), format!("> Recall  /(/\n{error}"));
    let shown = show(&lines, true, 80);
    assert!(shown.contains("\x1b[31mError: bad regex"), "{shown:?}");
}

#[test]
fn parallel_results_name_the_call_they_answer() {
    let lines = [
        recall("a", "one"),
        recall("b", "two"),
        reply("b", "no hits for two"),
        reply("a", "no hits for one"),
    ];
    assert_eq!(
        show(&lines, false, 80),
        "> Recall  /one/\n> Recall  /two/\n    Recall  /two/  no hits\n    Recall  /one/  no hits\n"
    );
}

#[test]
fn hidden_tools_stay_hidden() {
    let processor = StreamProcessor::with_options(false, false);
    let lines = [recall("a", "redial"), reply("a", RECALL)];
    assert_eq!(show_with(processor, &lines, 80), "");
}
