use std::path::Path;

use ralph_core::code_frame::{BlockKind, Spacing};
use ralph_core::stream::blocks::OutputBlock;
use serde_json::{json, Value};

use crate::markdown::MarkdownTheme;
use crate::render::code_frame::block_kind;
use crate::render::RenderContext;
use crate::stream_processor::render_block::render_block;
use crate::stream_processor::{StreamProcessor, VerboseToolsConfig};

enum Step {
    Line(String),
    Write(String, String),
}

fn say(id: &str, content: Value) -> Step {
    Step::Line(json!({"type":"assistant","message":{"id":id,"content":content}}).to_string())
}

fn text(id: &str, body: &str) -> Step {
    say(id, json!([{"type":"text","text":body}]))
}

fn call(id: &str, name: &str, input: Value) -> Step {
    say(
        &format!("m_{id}"),
        json!([{"type":"tool_use","id":id,"name":name,"input":input}]),
    )
}

fn reply(id: &str, content: Option<&str>, is_error: bool) -> Step {
    let mut result = json!({"type":"tool_result","tool_use_id":id,"is_error":is_error});
    if let Some(content) = content {
        result["content"] = json!(content);
    }
    Step::Line(json!({"type":"user","message":{"content":[result]}}).to_string())
}

fn write(path: &Path, content: &str) -> Step {
    Step::Write(path.display().to_string(), content.to_string())
}

fn spaced(
    ctx: &RenderContext<'_>,
    blocks: &[OutputBlock],
    markdown: Option<&MarkdownTheme>,
    spacing: &mut Spacing,
) -> String {
    let mut out = String::new();
    for block in blocks {
        let kind = match block {
            OutputBlock::Text(text) => block_kind(ctx, &text.chunk.chunk_type),
            _ => BlockKind::Flow,
        };
        spacing.append(&mut out, &render_block(ctx, block, markdown), kind);
    }
    out
}

fn assert_parity(steps: &[Step], verbose: &VerboseToolsConfig, highlight: bool) {
    let mut processor = StreamProcessor::with_options_and_verbose(highlight, true, verbose.clone());
    let mut spacing = Spacing::default();
    for step in steps {
        match step {
            Step::Write(path, content) => std::fs::write(path, content).unwrap(),
            Step::Line(line) => {
                let before = processor.output_blocks().len();
                let shown = processor.process_line(line).unwrap_or_default();
                let markdown = highlight.then_some(&processor.renderer.markdown);
                let ctx = processor.render_context();
                let blocks = &processor.output_blocks()[before..];
                let rendered = spaced(&ctx, blocks, markdown, &mut spacing);
                assert_eq!(
                    shown, rendered,
                    "line {line} verbose={verbose:?} highlight={highlight}"
                );
            }
        }
    }
    let before = processor.output_blocks().len();
    let markdown_theme = processor.renderer.markdown.clone();
    let highlighter = processor.renderer.code_highlighter.clone();
    let (diff, tools) = (
        processor.renderer.diff_colors,
        processor.renderer.tool_colors,
    );
    let (result, final_output) = processor.finish_rendered();
    let ctx = RenderContext::new(&highlighter, highlight)
        .with_diff(diff)
        .with_tools(tools);
    let markdown = highlight.then_some(&markdown_theme);
    let blocks = &result.output_blocks[before..];
    let rendered = spaced(&ctx, blocks, markdown, &mut spacing);
    assert_eq!(final_output, rendered);
}

#[test]
fn streamed_and_reprinted_blocks_match() {
    for body in [
        "```rust\n\nfn main() {}\n\n```\n```sh\nls\n```",
        "```rust\nlet a = 1;\nlet b = 2;",
    ] {
        let mut processor = StreamProcessor::with_highlighting(true);
        let event = json!({"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":body}]}});
        let mut streamed = processor
            .process_line(&event.to_string())
            .unwrap_or_default();
        let theme = processor.renderer.markdown.clone();
        let reprinted = crate::render::render_markdown(&processor.render_context(), body, &theme);
        streamed.push_str(&processor.finish_rendered().1);
        assert_eq!(streamed, reprinted, "{body:?}");
        assert!(!streamed.contains("```"), "{streamed:?}");
    }
}

fn assert_parity_everywhere(steps: &[Step]) {
    for verbose in [VerboseToolsConfig::new(), VerboseToolsConfig::all()] {
        for highlight in [false, true] {
            assert_parity(steps, &verbose, highlight);
        }
    }
}

fn many_lines(count: usize) -> String {
    (1..=count).map(|n| format!("line {n}\n")).collect()
}

#[test]
fn text_chunks_render_the_same_from_their_blocks() {
    assert_parity_everywhere(&[
        text(
            "m1",
            "# Title\n\n- one\n- two\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n",
        ),
        text("m1", "```rust\nfn main() {}\n```\n"),
        text("m1", "```diff\n-a\n+b\n```\nafter\n"),
        text("m2", "second reply\n"),
        text("m3", "tail without newline"),
    ]);
}

#[test]
fn bash_calls_and_results_render_the_same_from_their_blocks() {
    let long = many_lines(40);
    assert_parity_everywhere(&[
        call(
            "b1",
            "Bash",
            json!({"command":"ls -la","description":"List"}),
        ),
        reply("b1", Some("a.txt\nb.txt"), false),
        call("b2", "Bash", json!({"command":"seq 40"})),
        reply("b2", Some(&long), false),
        call("b3", "Bash", json!({"command":"false"})),
        reply("b3", Some("boom"), true),
        call("b4", "Bash", json!({"command":"true"})),
        reply("b4", None, false),
        call("b5", "Bash", json!({"command":"cat big"})),
        reply("b5", Some("x\n... (truncated)"), false),
    ]);
}

#[test]
fn search_and_read_tools_render_the_same_from_their_blocks() {
    assert_parity_everywhere(&[
        call(
            "g1",
            "Grep",
            json!({"pattern":"fn \\w+","path":"src","output_mode":"content","-i":true}),
        ),
        reply("g1", Some("src/a.rs:1:fn main\nsrc/b.rs:2:fn x"), false),
        call("g2", "Grep", json!({"pattern":"x"})),
        reply("g2", Some("no such dir"), true),
        call("g3", "Grep", json!({"pattern":"y"})),
        reply("g3", None, true),
        call(
            "r1",
            "Read",
            json!({"file_path":"src/main.rs","offset":2,"limit":5}),
        ),
        reply("r1", Some("     1→fn main() {}\n     2→"), false),
        call("r2", "Read", json!({})),
        reply("r2", Some("missing"), true),
        call("o1", "Glob", json!({"pattern":"**/*.rs","path":"src"})),
        reply("o1", Some("src/a.rs\nsrc/b/c.rs\n... (truncated)"), false),
        call("o2", "Glob", json!({})),
        reply("o2", None, true),
    ]);
}

#[test]
fn todo_and_other_tools_render_the_same_from_their_blocks() {
    let prompt = "a long prompt ".repeat(10);
    assert_parity_everywhere(&[
        call(
            "t1",
            "TodoWrite",
            json!({"todos":[{"content":"a","status":"completed","activeForm":"A"},{"content":"b"}]}),
        ),
        reply("t1", Some("Todos have been modified"), false),
        call("t2", "TodoWrite", json!({"todos":[]})),
        reply("t2", Some(&"bad ".repeat(80)), true),
        call("k1", "Task", json!({"prompt":prompt})),
        reply("k1", Some(&"done\n".repeat(60)), false),
        call("k2", "WebFetch", json!({"url":"https://example.com/a"})),
        reply("k2", None, false),
        call("k3", "Mystery", json!({"n":1})),
        reply("k3", Some("odd"), true),
        reply("unknown", Some("orphan"), false),
    ]);
}

#[test]
fn execute_calls_and_results_render_the_same_from_their_blocks() {
    let done = json!({"logs":["a","b"],"result":{"n":1},"traceId":"t-1"}).to_string();
    let failed = json!({"error":"boom\nline two","traceId":"t-2"}).to_string();
    assert_parity_everywhere(&[
        call(
            "x1",
            "mcp__mcptools__execute",
            json!({"code":"const a = 1;\nreturn a;\n","allowWrites":true,"timeoutSecs":30}),
        ),
        reply("x1", Some(&done), false),
        call("x2", "mcp__mcptools__execute", json!({"code":"throw 1"})),
        reply("x2", Some(&failed), true),
        call("x3", "mcp__mcptools__execute", json!({})),
        reply("x3", Some("not json"), true),
        call("x4", "mcp__mcptools__execute", json!({"code":"1"})),
        reply("x4", None, false),
    ]);
}

#[test]
fn memory_calls_and_results_render_the_same_from_their_blocks() {
    let hits = "#1 · user · 2026-12-06 · redial\n(zoom <id> for the full text)";
    assert_parity_everywhere(&[
        call("m1", "mcp__ralph-chat__recall", json!({"pattern":"redial"})),
        reply("m1", Some(hits), false),
        call("m2", "mcp__ralph-chat__zoom", json!({"id":"t7:0"})),
        call("m3", "mcp__ralph-chat__read", json!({})),
        reply("m3", None, false),
        reply("m2", Some("odd"), true),
    ]);
}

#[test]
fn subagent_calls_render_distinctly_with_parity() {
    let nested_tool = json!({
        "type":"assistant","parent_tool_use_id":"a1",
        "message":{"id":"s1","content":[{"type":"tool_use","id":"r1","name":"Read","input":{"file_path":"a.rs"}}]}
    })
    .to_string();
    let nested_result = json!({
        "type":"user","parent_tool_use_id":"a1",
        "message":{"content":[{"type":"tool_result","tool_use_id":"r1","content":"ok"}]}
    })
    .to_string();
    let steps = [
        call(
            "a1",
            "Agent",
            json!({"subagent_type":"evidence-collector","model":"haiku","description":"Inspect stream"}),
        ),
        Step::Line(nested_tool),
        Step::Line(nested_result),
        reply("a1", Some("Found 1 hit"), false),
        call(
            "a2",
            "invoke_subagent",
            json!({"TypeName":"research","Role":"Ping","Model":"flash_lite","Prompt":"Reply PONG."}),
        ),
        reply("a2", None, false),
        call(
            "a3",
            "send_message",
            json!({"Recipient":"conv-1","Message":"Check line 10"}),
        ),
        reply("a3", Some("delivered"), false),
        call(
            "a4",
            "Agent",
            json!({"subagent_type":"reviser","description":"Fix"}),
        ),
        reply("a4", Some("timed out"), true),
    ];
    assert_parity_everywhere(&steps);

    let mut proc = StreamProcessor::with_options(true, true);
    let mut out = String::new();
    for step in &steps {
        if let Step::Line(line) = step {
            out.push_str(&proc.process_line(line).unwrap_or_default());
        }
    }
    assert!(out.contains("◈ subagent"), "{out}");
    assert!(out.contains("evidence-collector"), "{out}");
    assert!(out.contains("[haiku]"), "{out}");
    assert!(out.contains("done (1 tool)"), "{out}");
    assert!(out.contains("launched"), "{out}");
    assert!(out.contains("failed: timed out"), "{out}");
    assert!(!out.to_lowercase().contains("worker"), "{out}");
}

#[test]
fn execute_code_shows_as_one_plain_line_per_code_line() {
    let mut processor =
        StreamProcessor::with_options_and_verbose(false, true, VerboseToolsConfig::new());
    let Step::Line(line) = call(
        "x1",
        "mcp__mcptools__execute",
        json!({"code":"const a = 1;\nreturn a;","allowSpend":true}),
    ) else {
        unreachable!()
    };
    let shown = processor.process_line(&line).unwrap_or_default();
    assert!(shown.contains("> mcptools execute [spend]\nconst a = 1;\nreturn a;\n"));
}

#[test]
fn edit_results_render_the_same_from_their_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.rs");
    let path = file.display().to_string();
    let long_old = many_lines(35);
    assert_parity_everywhere(&[
        write(&file, "fn a() {}\n"),
        call(
            "e1",
            "Edit",
            json!({"file_path":path,"old_string":"fn a() {}","new_string":"fn b() {}"}),
        ),
        write(&file, "fn b() {}\n"),
        reply("e1", Some("The file was updated"), false),
        call(
            "e2",
            "Edit",
            json!({"file_path":path,"old_string":"same","new_string":"same"}),
        ),
        reply("e2", Some("ok"), false),
        call(
            "e3",
            "Edit",
            json!({"file_path":path,"old_string":long_old,"new_string":""}),
        ),
        reply("e3", Some("ok"), false),
        call("e4", "Edit", json!({"file_path":path})),
        write(&file, "fn c() {}\n"),
        reply("e4", Some("ok"), false),
        call("e5", "Edit", json!({"file_path":path})),
        reply("e5", Some("ok"), false),
        call(
            "e6",
            "Edit",
            json!({"file_path":path,"old_string":"a","new_string":"b"}),
        ),
        reply("e6", Some("-a\n+b"), false),
        call("e7", "Edit", json!({"old_string":"a"})),
        reply("e7", Some("-a\n+b"), false),
        call(
            "e8",
            "Edit",
            json!({"file_path":path,"old_string":"a","new_string":"b"}),
        ),
        reply("e8", Some("no match"), true),
        call(
            "e9",
            "Edit",
            json!({"file_path":dir.path().join("gone.rs").display().to_string()}),
        ),
        reply("e9", Some("ok"), false),
    ]);
}

#[test]
fn write_results_render_the_same_from_their_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let fresh = dir.path().join("new.py");
    let empty = dir.path().join("empty.txt");
    let old = dir.path().join("old.rs");
    let path = |p: &Path| p.display().to_string();
    assert_parity_everywhere(&[
        Step::Write(path(&old), "a\n".to_string()),
        call(
            "w1",
            "Write",
            json!({"file_path":path(&fresh),"content":"x"}),
        ),
        write(&fresh, &many_lines(55)),
        reply("w1", Some("created"), false),
        call(
            "w2",
            "Write",
            json!({"file_path":path(&empty),"content":""}),
        ),
        write(&empty, ""),
        reply("w2", Some("created"), false),
        call("w3", "Write", json!({"file_path":path(&old),"content":"b"})),
        write(&old, "b\n"),
        reply("w3", Some("updated"), false),
        call("w4", "Write", json!({"file_path":path(&old),"content":"b"})),
        reply("w4", Some("updated"), false),
        call(
            "w5",
            "Write",
            json!({"file_path":path(&dir.path().join("never.rs")),"content":"z"}),
        ),
        reply("w5", Some("ok"), false),
        call("w6", "Write", json!({"file_path":path(&old),"content":"c"})),
        reply("w6", Some("denied"), true),
    ]);
    std::fs::remove_file(&fresh).unwrap();
    std::fs::remove_file(&empty).unwrap();
    std::fs::write(&old, "a\n").unwrap();
}

fn notebook(cells: &[&str]) -> String {
    let cells: Vec<Value> = cells
        .iter()
        .enumerate()
        .map(|(n, source)| json!({"id":format!("c{n}"),"cell_type":"code","source":source}))
        .collect();
    json!({"cells":cells}).to_string()
}

#[test]
fn notebook_results_render_the_same_from_their_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("n.ipynb");
    let path = file.display().to_string();
    assert_parity_everywhere(&[
        write(&file, &notebook(&["x = 1\n", "y = 2\n"])),
        call(
            "n1",
            "NotebookEdit",
            json!({"notebook_path":path,"cell_id":"c0","new_source":"x = 3\n","cell_type":"code"}),
        ),
        write(&file, &notebook(&["x = 3\n", "y = 2\n"])),
        reply("n1", Some("updated"), false),
        call(
            "n2",
            "NotebookEdit",
            json!({"notebook_path":path,"cell_number":1,"edit_mode":"delete"}),
        ),
        write(&file, &notebook(&["x = 3\n"])),
        reply("n2", Some("deleted"), false),
        call(
            "n3",
            "NotebookEdit",
            json!({"notebook_path":path,"cell_id":"c0","new_source":"x = 3\n","cell_type":"markdown","edit_mode":"insert"}),
        ),
        reply("n3", Some("same"), false),
        call(
            "n4",
            "NotebookEdit",
            json!({"notebook_path":path,"cell_id":"c9","new_source":"q"}),
        ),
        reply("n4", Some("ok"), false),
        call(
            "n5",
            "NotebookEdit",
            json!({"notebook_path":path,"cell_id":"c0","new_source":"q"}),
        ),
        reply("n5", Some("bad cell"), true),
    ]);
}

impl StreamProcessor {
    pub(crate) fn render_test_blocks(&self, blocks: &[OutputBlock], width: u16) -> String {
        let ctx = self
            .render_context()
            .with_viewport(crate::render::Viewport::fixed(width, 24));
        blocks
            .iter()
            .map(|block| render_block(&ctx, block, None))
            .collect()
    }
}

#[test]
fn live_replay_resize_and_image_pieces_match() -> Result<(), crate::highlight::ThemeError> {
    use crate::render::{render_text_block_with, Viewport};
    use crate::stream_processor::BlockRenderer;
    use ralph_core::chunk::{ChunkType, ParsedChunk};
    use ralph_core::program_status::MarkdownLinks;

    let mut renderer = BlockRenderer::new(None, false)?.with_links(MarkdownLinks::Rex);
    let chunk = ParsedChunk {
        chunk_type: ChunkType::Prose,
        content: "[first long link](https://a) [second](https://a)".to_string(),
    };
    let live = renderer.render(&[OutputBlock::text(chunk.clone())]);
    let render = |width| {
        let ctx = renderer
            .render_context()
            .with_viewport(Viewport::fixed(width, 24));
        render_text_block_with(&ctx, &chunk, None, &|_| None)
    };
    let narrow = render(8);
    let replay = render(8);
    let wide = render(40);
    assert_eq!(narrow, replay);
    assert!(!narrow.contains("\x1b["));
    assert!(narrow.lines().count() > 1);
    let ids = |s: &str| {
        s.split("\x1b]8;id=")
            .skip(1)
            .filter_map(|part| part.split_once(';').map(|(id, _)| id.to_string()))
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(ids(&narrow), ids(&wide));
    assert_eq!(ids(&narrow).len(), 2);
    assert!(narrow.ends_with("\x1b]8;;\x1b\\"));
    assert_eq!(ids(&live), ids(&wide));
    let mut image_ctx = renderer
        .render_context()
        .with_viewport(Viewport::fixed(40, 24));
    image_ctx.images = Some(crate::render::ImageSettings {
        placement: ralph_core::kitty::Placement::Direct,
        cell_px: None,
    });
    let image_chunk = ParsedChunk {
        chunk_type: ChunkType::Prose,
        content: "[before](https://a)\n![image](/missing.png)\n[after](https://b)".to_string(),
    };
    let image_pieces = render_text_block_with(&image_ctx, &image_chunk, None, &|_| None);
    let image_replay = render_text_block_with(&image_ctx, &image_chunk, None, &|_| None);
    assert_eq!(image_pieces, image_replay);
    assert_eq!(ids(&image_pieces).len(), 2);
    let default = BlockRenderer::new(None, false)?;
    let visible = render_text_block_with(&default.render_context(), &chunk, None, &|_| None);
    assert!(visible.contains("https://a") && !visible.contains("\x1b]8;"));
    Ok(())
}
