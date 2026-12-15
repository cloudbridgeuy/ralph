use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use crate::chat_send_it::is_step_result_tool;
use crate::chunk::{split_lines_preserve_trailing, ChunkType, ParsedChunk, StreamingChunkBuffer};
use crate::directive::split_text_around_directives;
use crate::kitty::{parse_image_markers, Segment};
use crate::stream::{
    extract_costs_from_events_or_default, extract_metadata_from_events_or_default,
    parse_stream_line, BuiltinTool, MessageId, ParsedLine, StreamEvent, ToolCallId, ToolInvocation,
    ToolName, ToolResultBody,
};

use super::block_builders::build_tool_invocation_block;
use super::memory_view::MemoryCall;
use super::output_block::{ImageFile, OutputBlock, TextBlock, ToolResultVariant};
use super::result_handlers::{build_result_block, Snapshot};
use super::snapshot_capture::{
    capture_edit_snapshot, capture_notebook_snapshot, capture_write_snapshot,
};
use super::subagent::{classify_subagent, SubagentTracker};
use super::types::{StreamProcessorResult, VerboseToolsConfig};
use super::Files;

mod live;
mod partial;
pub use live::LiveOutput;
use partial::Partial;

pub struct StreamCollector {
    events: Vec<StreamEvent>,
    chunk_buffer: StreamingChunkBuffer,
    streamed_len: usize,
    current_message_id: Option<MessageId>,
    collected_chunks: Vec<ParsedChunk>,
    parse_errors: Vec<(String, String)>,
    response_count: usize,
    pending_invocations: HashMap<ToolCallId, ToolInvocation>,
    pending_snapshots: HashMap<ToolCallId, Snapshot>,
    pending_tool_ids: HashSet<ToolCallId>,
    subagents: SubagentTracker,
    output_blocks: Vec<OutputBlock>,
    show_tool_invocations: bool,
    verbose_tools_config: VerboseToolsConfig,
    partial: Option<Partial>,
}

fn text_blocks(chunk: ParsedChunk, files: &dyn Files) -> Vec<TextBlock> {
    let chunks = match &chunk.chunk_type {
        ChunkType::Prose => split_text_around_directives(&chunk.content),
        _ => vec![chunk],
    };
    chunks
        .into_iter()
        .map(|chunk| TextBlock {
            images: image_files(&chunk, files),
            chunk,
        })
        .collect()
}

fn image_files(chunk: &ParsedChunk, files: &dyn Files) -> Vec<ImageFile> {
    match chunk.chunk_type {
        ChunkType::Prose => parse_image_markers(&chunk.content)
            .into_iter()
            .filter_map(|segment| match segment {
                Segment::Image { path, .. } => Some(files.image(&path)),
                Segment::Text(_) => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn capture_snapshot(invocation: &ToolInvocation, files: &dyn Files) -> Option<Snapshot> {
    match invocation.name {
        ToolName::Builtin(BuiltinTool::Edit) => {
            capture_edit_snapshot(invocation, files).map(Snapshot::Edit)
        }
        ToolName::Builtin(BuiltinTool::Write) => {
            capture_write_snapshot(invocation, files).map(Snapshot::Write)
        }
        ToolName::Builtin(BuiltinTool::NotebookEdit) => {
            capture_notebook_snapshot(invocation, files).map(Snapshot::Notebook)
        }
        _ => None,
    }
}

fn is_unreadable(line: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(line)
        .ok()
        .is_none_or(|value| value["type"] == "assistant")
}

impl StreamCollector {
    pub fn new(show_tool_invocations: bool, verbose_tools_config: VerboseToolsConfig) -> Self {
        Self {
            events: Vec::new(),
            chunk_buffer: StreamingChunkBuffer::with_prose_threshold(usize::MAX),
            streamed_len: 0,
            current_message_id: None,
            collected_chunks: Vec::new(),
            parse_errors: Vec::new(),
            response_count: 0,
            pending_invocations: HashMap::new(),
            pending_snapshots: HashMap::new(),
            pending_tool_ids: HashSet::new(),
            subagents: SubagentTracker::default(),
            output_blocks: Vec::new(),
            show_tool_invocations,
            verbose_tools_config,
            partial: None,
        }
    }

    pub fn process_line(&mut self, line: &str, files: &dyn Files) -> Vec<OutputBlock> {
        live::only_blocks(self.process_live_line(line, files))
    }

    fn process_plain_line(&mut self, line: &str, files: &dyn Files) -> Vec<OutputBlock> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        match parse_stream_line(trimmed) {
            ParsedLine::Event(event) => self.process_event(event, files),
            ParsedLine::Empty => Vec::new(),
            ParsedLine::Error { line: _, error } => {
                self.parse_errors.push((trimmed.to_string(), error));
                Vec::new()
            }
        }
    }

    pub fn finish(self, files: &dyn Files) -> (Vec<OutputBlock>, StreamProcessorResult) {
        let (output, result) = self.finish_live(false, files);
        (live::only_blocks(output), result)
    }

    pub fn finish_live(
        mut self,
        failed: bool,
        files: &dyn Files,
    ) -> (Vec<LiveOutput>, StreamProcessorResult) {
        let flushed = self.flush_pending_chunks(files);
        let flushed = match self.partial.take() {
            Some(partial) => {
                let (shown, unconfirmed) = partial.finish(files);
                if failed {
                    self.output_blocks.extend(unconfirmed);
                }
                shown
            }
            None => live::blocks(flushed),
        };
        let result = StreamProcessorResult {
            chunks: self.collected_chunks,
            metadata: extract_metadata_from_events_or_default(&self.events),
            costs: extract_costs_from_events_or_default(&self.events),
            output_blocks: self.output_blocks,
            unreadable_lines: self
                .parse_errors
                .iter()
                .filter(|(line, _)| is_unreadable(line))
                .count(),
            print: None,
            fx: None,
        };
        (flushed, result)
    }

    pub fn parse_errors(&self) -> &[(String, String)] {
        &self.parse_errors
    }

    pub fn response_count(&self) -> usize {
        self.response_count
    }

    pub fn output_blocks(&self) -> &[OutputBlock] {
        &self.output_blocks
    }

    pub fn is_showing_tool_invocations(&self) -> bool {
        self.show_tool_invocations
    }

    pub fn verbose_tools_config(&self) -> &VerboseToolsConfig {
        &self.verbose_tools_config
    }

    pub fn pending_invocation_count(&self) -> usize {
        self.pending_invocations.len()
    }

    pub fn pending_tool_count(&self) -> usize {
        self.pending_tool_ids.len()
    }

    pub fn pending_subagent_count(&self) -> usize {
        self.subagents.active_spawn_count()
    }

    pub fn pending_snapshot_count(&self) -> usize {
        self.pending_snapshots.len()
    }

    pub fn process_event(&mut self, event: StreamEvent, files: &dyn Files) -> Vec<OutputBlock> {
        let out = self.process_event_ref(&event, files);
        self.events.push(event);
        out
    }

    fn process_event_ref(&mut self, event: &StreamEvent, files: &dyn Files) -> Vec<OutputBlock> {
        let mut out = Vec::new();

        match event {
            StreamEvent::Assistant(assistant_event) => {
                let new_message_id = assistant_event.message.id.clone();
                let is_new_response =
                    new_message_id != self.current_message_id && self.current_message_id.is_some();

                if is_new_response {
                    out.extend(self.flush_pending_chunks(files));
                    out.push(self.emit(OutputBlock::separator()));
                    self.response_count += 1;
                } else if self.current_message_id.is_none() {
                    self.response_count = 1;
                }
                self.current_message_id = new_message_id;

                let tool_invocations = assistant_event.extract_tool_invocations();
                if !tool_invocations.is_empty() {
                    out.extend(self.flush_pending_chunks(files));
                }

                for invocation in &tool_invocations {
                    self.pending_tool_ids.insert(invocation.id.clone());
                    if let Some(call) = classify_subagent(invocation) {
                        self.subagents.on_invocation(invocation.id.clone(), &call);
                    }
                    if !self.show_tool_invocations {
                        continue;
                    }
                    self.pending_invocations
                        .insert(invocation.id.clone(), invocation.clone());
                    if let Some(snapshot) = capture_snapshot(invocation, files) {
                        self.pending_snapshots
                            .insert(invocation.id.clone(), snapshot);
                    }
                    if is_step_result_tool(&invocation.name) {
                        continue;
                    }
                    let block = build_tool_invocation_block(invocation, &self.verbose_tools_config);
                    out.push(self.emit(block));
                }

                let text = assistant_event.extract_text();
                if !text.is_empty() {
                    out.extend(self.collect_text(&text, files));
                }
            }
            StreamEvent::User(user_event) => {
                for result in &user_event.message.content {
                    let tool_use_id = result.tool_use_id.as_ref();
                    if let Some(id) = tool_use_id {
                        self.pending_tool_ids.remove(id);
                    }
                    let subagent_outcome = tool_use_id.and_then(|id| {
                        self.subagents
                            .on_result(id, result.is_error(), result.output())
                    });
                    if !self.show_tool_invocations {
                        continue;
                    }
                    let invocation = tool_use_id.and_then(|id| self.pending_invocations.remove(id));
                    let snapshot = tool_use_id.and_then(|id| self.pending_snapshots.remove(id));

                    let ToolResultBody::Visible { outcome, .. } = &result.body else {
                        continue;
                    };
                    if let Some(subagent) = subagent_outcome {
                        let display_name = invocation
                            .as_ref()
                            .map_or(Cow::Borrowed("Unknown"), |inv| inv.name.as_wire_name());
                        let block = OutputBlock::tool_result(
                            display_name,
                            outcome.is_error(),
                            ToolResultVariant::Subagent { outcome: subagent },
                        );
                        out.push(self.emit(block));
                        continue;
                    }
                    let is_step_result = !outcome.is_error()
                        && invocation
                            .as_ref()
                            .is_some_and(|inv| is_step_result_tool(&inv.name));
                    if is_step_result {
                        continue;
                    }

                    let mut block = build_result_block(
                        &self.verbose_tools_config,
                        result,
                        invocation.as_ref(),
                        snapshot,
                        files,
                    );
                    if let Some(invocation) = &invocation {
                        self.name_memory_call(&mut block, invocation);
                    }
                    out.push(self.emit(block));
                }
            }
            StreamEvent::SubagentAssistant {
                parent_tool_use_id,
                event: nested,
            } => {
                let count = nested.extract_tool_invocations().len();
                if count > 0 {
                    self.subagents.on_nested_tools(parent_tool_use_id, count);
                }
            }
            StreamEvent::SubagentUser { .. } | StreamEvent::System(_) | StreamEvent::Result(_) => {}
        }

        out
    }

    fn name_memory_call(&self, block: &mut OutputBlock, invocation: &ToolInvocation) {
        let (OutputBlock::ToolResult(result), Some(mut call)) =
            (block, MemoryCall::from_invocation(invocation))
        else {
            return;
        };
        let shown = build_tool_invocation_block(invocation, &self.verbose_tools_config);
        call.apart =
            !self.pending_invocations.is_empty() || self.output_blocks.last() != Some(&shown);
        result.tool_name = call.result_name(&invocation.name.as_wire_name());
    }

    fn emit(&mut self, block: OutputBlock) -> OutputBlock {
        self.output_blocks.push(block.clone());
        block
    }

    fn emit_chunks(&mut self, chunks: Vec<ParsedChunk>, files: &dyn Files) -> Vec<OutputBlock> {
        chunks
            .into_iter()
            .flat_map(|chunk| text_blocks(chunk, files))
            .map(|block| {
                self.collected_chunks.push(block.chunk.clone());
                self.emit(OutputBlock::Text(block))
            })
            .collect()
    }

    fn collect_text(&mut self, text: &str, files: &dyn Files) -> Vec<OutputBlock> {
        let mut blocks = Vec::new();
        for line in split_lines_preserve_trailing(text) {
            let chunks = self.chunk_buffer.process_line(line);
            blocks.extend(self.emit_chunks(chunks, files));
        }
        blocks
    }

    pub fn flush_streamed(&mut self, files: &dyn Files) -> Vec<OutputBlock> {
        self.flush_streamed_from(files, 0)
    }

    fn flush_streamed_from(&mut self, files: &dyn Files, start: usize) -> Vec<OutputBlock> {
        let chunks = self.chunk_buffer.finish();
        let shown = self.emit_chunks(chunks, files);
        for block in self.output_blocks.split_off(self.streamed_len) {
            self.append_streamed(block, start);
        }
        self.streamed_len = self.output_blocks.len();
        shown.into_iter().filter_map(trim_streamed).collect()
    }

    fn append_streamed(&mut self, mut block: OutputBlock, start: usize) {
        if let Some(prev) = self.output_blocks[start..].last_mut().and_then(prose_mut) {
            match prose_mut(&mut block) {
                Some(next) => return prev.push_str(next),
                None => prev.truncate(prev.trim_end_matches('\n').len()),
            }
        } else if let Some(next) = prose_mut(&mut block) {
            *next = next.trim_start_matches('\n').to_string();
            if next.is_empty() {
                return;
            }
        }
        self.output_blocks.push(block);
    }

    pub fn flush_pending_chunks(&mut self, files: &dyn Files) -> Vec<OutputBlock> {
        let chunks = self.chunk_buffer.finish();
        self.emit_chunks(chunks, files)
    }
}

fn prose_mut(block: &mut OutputBlock) -> Option<&mut String> {
    match block {
        OutputBlock::Text(text) if text.chunk.chunk_type == ChunkType::Prose => {
            Some(&mut text.chunk.content)
        }
        _ => None,
    }
}

fn trim_streamed(block: OutputBlock) -> Option<OutputBlock> {
    match block {
        OutputBlock::Text(mut text) if text.chunk.chunk_type == ChunkType::Prose => {
            text.chunk.content = text.chunk.content.trim_matches('\n').to_string();
            (!text.chunk.content.is_empty()).then_some(OutputBlock::Text(text))
        }
        other => Some(other),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;

    use super::super::{
        Files, ImageFile, OutputBlock, StreamCollector, ToolResultVariant, VerboseToolsConfig,
    };

    struct FakeFiles(HashMap<&'static str, &'static str>);

    impl Files for FakeFiles {
        fn read_text(&self, path: &Path) -> Option<String> {
            self.0
                .get(path.to_str()?)
                .map(|content| content.to_string())
        }

        fn exists(&self, path: &Path) -> bool {
            path.to_str().is_some_and(|p| self.0.contains_key(p))
        }

        fn image(&self, path: &str) -> ImageFile {
            ImageFile {
                path: path.to_string(),
                shown: path.into(),
                bytes: self.0.get(path).map(|content| content.as_bytes().to_vec()),
            }
        }
    }

    fn feed(collector: &mut StreamCollector, files: &FakeFiles, line: &str) -> Vec<OutputBlock> {
        collector.process_line(line, files)
    }

    #[test]
    fn agy_events_render_like_claude_lines() {
        use crate::worker::{agy_stream_events, AgyEvent, AgyUsage, StopReason};
        use serde_json::json;

        let updates = [
            json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Reading it.\n"}}),
            json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "name": "Read", "rawInput": {"file_path": "a.rs"}}),
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed", "rawOutput": {"output": "fn main() {}"}}),
        ];
        let usage = AgyUsage {
            total: 150,
            input: 120,
            output: 30,
            read: Some(30),
            write: None,
            thought: None,
        };
        let files = FakeFiles(HashMap::new());

        let mut agy = StreamCollector::new(true, VerboseToolsConfig::default());
        let mut agy_blocks = Vec::new();
        let done = AgyEvent::Done {
            stop_reason: StopReason::EndTurn,
            usage: Some(&usage),
        };
        let events = updates
            .iter()
            .flat_map(|update| agy_stream_events(&AgyEvent::Update(update)))
            .chain(agy_stream_events(&done));
        for event in events {
            agy_blocks.extend(agy.process_event(event, &files));
        }
        let (flushed, agy_result) = agy.finish(&files);
        agy_blocks.extend(flushed);

        let lines = [
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Reading it.\n"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"a.rs"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"fn main() {}","is_error":false}]}}"#,
            r#"{"type":"result","subtype":"success","terminal_reason":"end_turn","usage":{"input_tokens":90,"output_tokens":30,"cache_read_input_tokens":30,"cache_creation_input_tokens":0}}"#,
        ];
        let mut claude = StreamCollector::new(true, VerboseToolsConfig::default());
        let mut claude_blocks = Vec::new();
        for line in lines {
            claude_blocks.extend(feed(&mut claude, &files, line));
        }
        let (flushed, claude_result) = claude.finish(&files);
        claude_blocks.extend(flushed);

        assert!(!agy_blocks.is_empty());
        assert_eq!(format!("{agy_blocks:?}"), format!("{claude_blocks:?}"));
        assert_eq!(agy_result.costs.cost_usd, None);
        let usage = agy_result.costs.usage.unwrap();
        assert_eq!(usage.cache_read_input_tokens, Some(30));
        assert_eq!(usage.input_tokens, 90);
        assert_eq!(
            agy_result.costs.terminal_reason,
            claude_result.costs.terminal_reason
        );
    }

    fn unreadable_lines(lines: &[&str]) -> usize {
        let files = FakeFiles(HashMap::new());
        let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
        for line in lines {
            feed(&mut collector, &files, line);
        }
        collector.finish(&files).1.unreadable_lines
    }

    #[test]
    fn an_assistant_line_split_by_a_newline_counts_two_unreadable_lines() {
        let halves = [
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"stub reply"#,
            r#""}]}}"#,
        ];
        assert_eq!(unreadable_lines(&halves), 2);
    }

    #[test]
    fn an_unknown_event_type_is_not_an_unreadable_line() {
        let lines = [r#"{"type":"rate_limit_event"}"#];
        assert_eq!(unreadable_lines(&lines), 0);
    }

    #[test]
    fn an_assistant_line_that_fails_to_parse_is_an_unreadable_line() {
        let lines = [r#"{"type":"assistant","message":{"content":[{"type":"text","text":4}]}}"#];
        assert_eq!(unreadable_lines(&lines), 1);
    }

    #[test]
    fn a_claude_result_of_text_blocks_reads_like_one_string() {
        let files = FakeFiles(HashMap::new());
        let blocks = |content: &str| {
            let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
            let line = format!(
                r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"t1","content":{content}}}]}}}}"#
            );
            feed(&mut collector, &files, &line)
        };
        let joined = blocks(
            r#"[{"type":"text","text":"one"},{"type":"image","source":{}},{"type":"text","text":"two"}]"#,
        );
        assert_eq!(joined, blocks(r#""one\n[image]\ntwo""#));
        assert_eq!(joined.len(), 1);
    }

    fn claude_result_blocks(content: &str, is_error: bool) -> Vec<OutputBlock> {
        let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
        let line = format!(
            r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"t1","content":{content},"is_error":{is_error}}}]}}}}"#
        );
        feed(&mut collector, &FakeFiles(HashMap::new()), &line)
    }

    const REFERENCES: &str =
        r#"[{"type":"tool_reference","tool_name":"a"},{"type":"tool_reference","tool_name":"b"}]"#;

    #[test]
    fn a_result_of_only_tool_references_is_hidden_and_clears_its_call() {
        let files = FakeFiles(HashMap::new());
        let recall = r#"{"type":"tool_use","id":"t2","name":"mcp__ralph-chat__recall","input":{"pattern":"redial"}}"#;
        let recall_result = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","content":"no hits for redial"}]}}"#;
        let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
        let calls = feed(
            &mut collector,
            &files,
            &format!(
                r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"t1","name":"ToolSearch","input":{{}}}},{recall}]}}}}"#
            ),
        );
        assert_eq!((calls.len(), collector.pending_invocation_count()), (2, 2));
        let hidden = feed(
            &mut collector,
            &files,
            &format!(
                r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"t1","content":{REFERENCES}}}]}}}}"#
            ),
        );
        assert_eq!(hidden, vec![]);
        assert_eq!(collector.pending_invocation_count(), 1);

        let mut alone = StreamCollector::new(true, VerboseToolsConfig::default());
        feed(
            &mut alone,
            &files,
            &format!(r#"{{"type":"assistant","message":{{"content":[{recall}]}}}}"#),
        );
        assert_eq!(
            feed(&mut collector, &files, recall_result),
            feed(&mut alone, &files, recall_result)
        );
        assert_eq!(collector.pending_invocation_count(), 0);
    }

    #[test]
    fn a_mixed_result_leaves_out_its_tool_references() {
        let mixed = r#"[{"type":"tool_reference","tool_name":"a"},{"type":"text","text":"one"},{"type":"image","source":{}},{"type":"odd"}]"#;
        for is_error in [false, true] {
            assert_eq!(
                claude_result_blocks(mixed, is_error),
                claude_result_blocks(r#""one\n[image]\n[odd]""#, is_error)
            );
        }
    }

    #[test]
    fn an_error_of_only_tool_references_still_shows() {
        assert_eq!(
            claude_result_blocks(REFERENCES, true),
            claude_result_blocks(r#""[tool_reference]\n[tool_reference]""#, true)
        );
    }

    #[test]
    fn results_without_tool_references_still_show() {
        for content in [
            "[]",
            "null",
            r#""[tool_reference]""#,
            r#"[{"type":"image"}]"#,
            r#"[{"type":"odd"}]"#,
        ] {
            assert_eq!(claude_result_blocks(content, false).len(), 1, "{content}");
        }
    }

    #[test]
    fn agy_memory_calls_make_the_same_blocks_as_claude() {
        use crate::worker::{agy_stream_events, AgyEvent};
        use serde_json::json;

        let updates = [
            json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "name": "mcp_ralph-chat_recall", "rawInput": {"pattern": "redial"}}),
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed", "rawOutput": {"output": "no hits for redial"}}),
        ];
        let files = FakeFiles(HashMap::new());
        let mut agy = StreamCollector::new(true, VerboseToolsConfig::default());
        let mut agy_blocks = Vec::new();
        for event in updates
            .iter()
            .flat_map(|update| agy_stream_events(&AgyEvent::Update(update)))
        {
            agy_blocks.extend(agy.process_event(event, &files));
        }
        let mut claude = StreamCollector::new(true, VerboseToolsConfig::default());
        let mut claude_blocks = Vec::new();
        for line in [
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"mcp__ralph-chat__recall","input":{"pattern":"redial"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"no hits for redial"}]}]}}"#,
        ] {
            claude_blocks.extend(feed(&mut claude, &files, line));
        }
        assert_eq!(agy_blocks, claude_blocks);
    }

    #[test]
    fn agy_search_mcp_result_renders_hits_not_no_output() {
        use super::super::memory_view::{result_lines, MemoryCall};
        use crate::worker::{AgyEvent, AgyStream};
        use serde_json::json;

        let rows = "#12 · user · 2026-12-01 · prose short story presentation\n\
                    #34 · assistant · 2026-12-02 · rust types summary";
        let updates = [
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "s1",
                "name": "mcp_ralph-chat_search",
                "rawInput": {"query": "prose \"short story\" presentation rust types"}
            }),
            json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "s1",
                "status": "in_progress",
                "content": [{"type": "content", "content": {"type": "text", "text": rows}}]
            }),
            json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "s1",
                "status": "completed"
            }),
        ];
        let files = FakeFiles(HashMap::new());
        let mut stream = AgyStream::default();
        let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
        let mut blocks = Vec::new();
        for update in &updates {
            for event in stream.events(&AgyEvent::Update(update)) {
                blocks.extend(collector.process_event(event, &files));
            }
        }
        let Some(OutputBlock::ToolResult(result)) = blocks.last() else {
            panic!("expected tool result block: {blocks:?}");
        };
        let Some(call) = MemoryCall::from_result_name(&result.tool_name) else {
            panic!("expected memory call name: {}", result.tool_name);
        };
        let ToolResultVariant::Default { content } = &result.variant else {
            panic!("expected default variant: {:?}", result.variant);
        };
        let rendered: Vec<String> = result_lines(&call, result.is_error, content.as_deref(), 80)
            .iter()
            .map(|line| line.iter().map(|span| span.text.as_str()).collect())
            .collect();
        let joined = rendered.join("\n");
        assert!(joined.contains("2 hits"), "{joined}");
        assert!(joined.contains("#12"), "{joined}");
        assert!(joined.contains("#34"), "{joined}");
        assert!(!joined.contains("(no output)"), "{joined}");
    }

    #[test]
    fn markdown_image_line_carries_the_file_bytes() {
        let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
        let files = FakeFiles(HashMap::from([("pic.png", "PNG")]));
        let line = r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"![alt](pic.png)\n"}]}}"#;
        let mut blocks = feed(&mut collector, &files, line);
        blocks.extend(collector.finish(&files).0);
        let images: Vec<_> = blocks
            .into_iter()
            .filter_map(|block| match block {
                OutputBlock::Text(text) => Some(text.images),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(
            images,
            vec![ImageFile {
                path: "pic.png".into(),
                shown: "pic.png".into(),
                bytes: Some(b"PNG".to_vec()),
            }]
        );
    }

    #[test]
    fn edit_result_carries_the_diff_between_the_fake_file_versions() {
        let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
        let before = FakeFiles(HashMap::from([("/f.rs", "one\n")]));
        let after = FakeFiles(HashMap::from([("/f.rs", "two\n")]));

        feed(
            &mut collector,
            &before,
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"e1","name":"Edit","input":{"file_path":"/f.rs"}}]}}"#,
        );
        let blocks = feed(
            &mut collector,
            &after,
            r#"{"type":"user","message":{"id":"u1","content":[{"type":"tool_result","tool_use_id":"e1","content":"ok","is_error":false}]}}"#,
        );

        let [OutputBlock::ToolResult(result)] = blocks.as_slice() else {
            panic!("expected one tool result, got {blocks:?}");
        };
        let ToolResultVariant::EditDiff { diff_content, .. } = &result.variant else {
            panic!("expected an edit diff, got {:?}", result.variant);
        };
        assert!(diff_content.contains("-one\n+two\n"), "{diff_content}");
    }

    #[test]
    fn a_second_assistant_message_id_yields_a_separator() {
        let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
        let files = FakeFiles(HashMap::new());

        feed(
            &mut collector,
            &files,
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"hello\n"}]}}"#,
        );
        let blocks = feed(
            &mut collector,
            &files,
            r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"text","text":"again\n"}]}}"#,
        );

        assert!(blocks.contains(&OutputBlock::Separator), "{blocks:?}");
    }

    fn agy_reply(chunks: &[&str]) -> String {
        use crate::worker::{AgyEvent, AgyStream, StopReason};
        use serde_json::json;

        let files = FakeFiles(HashMap::new());
        let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
        let mut stream = AgyStream::default();
        let done = AgyEvent::Done {
            stop_reason: StopReason::EndTurn,
            usage: None,
        };
        let updates: Vec<_> = chunks
            .iter()
            .map(|text| json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}))
            .collect();
        let events = updates
            .iter()
            .map(AgyEvent::Update)
            .chain(std::iter::once(done));
        for event in events {
            for stream_event in stream.events(&event) {
                collector.process_event(stream_event, &files);
            }
            collector.flush_streamed(&files);
        }
        let (_, result) = collector.finish(&files);

        super::super::output_block::extract_response_text(&result.output_blocks).unwrap()
    }

    #[test]
    fn agy_lines_are_shown_before_the_turn_ends() {
        use crate::worker::{AgyEvent, AgyStream};
        use serde_json::json;

        let files = FakeFiles(HashMap::new());
        let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
        let mut stream = AgyStream::default();
        let shown: Vec<_> = ["1. first story.\n", "2. second", " story.\n3. third"]
            .iter()
            .map(|text| json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}))
            .flat_map(|update| {
                let mut blocks: Vec<_> = stream
                    .events(&AgyEvent::Update(&update))
                    .into_iter()
                    .flat_map(|event| collector.process_event(event, &files))
                    .collect();
                blocks.extend(collector.flush_streamed(&files));
                blocks
            })
            .collect();
        let text = super::super::output_block::extract_response_text(&shown).unwrap();
        assert!(text.contains("2. second story."), "{text}");
        assert!(!text.contains("3. third"), "{text}");
    }

    #[test]
    fn agy_multi_line_reply_is_stored_as_the_raw_text() {
        let raw = "Intro line.\n\nSecond paragraph\nstill second.\n\n- one\n- two\n\n```rust\nfn a() {}\n\nfn b() {}\n```\n\nDone.";
        let chunks: Vec<String> = raw
            .chars()
            .collect::<Vec<_>>()
            .chunks(7)
            .map(|piece| piece.iter().collect())
            .collect();
        let refs: Vec<&str> = chunks.iter().map(String::as_str).collect();
        assert_eq!(agy_reply(&refs), raw);
    }

    #[test]
    fn agy_chunks_split_at_a_token_boundary_join_without_a_newline() {
        assert_eq!(agy_reply(&["PING-", "1"]), "PING-1");
    }

    #[test]
    fn agy_chunks_split_mid_word_join_without_a_newline() {
        assert_eq!(agy_reply(&["inter", "rupt now"]), "interrupt now");
    }

    #[test]
    fn agy_chunks_read_the_same_as_one_chunk() {
        assert_eq!(agy_reply(&["a\nb", "\n\nc"]), agy_reply(&["a\nb\n\nc"]));
    }

    #[test]
    fn an_agy_turn_row_records_the_live_model() {
        use crate::worker::{AgyEvent, AgyStream, StopReason};
        use serde_json::json;

        let files = FakeFiles(HashMap::new());
        let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
        let mut stream = AgyStream::for_model("gemini-4-neon-high");
        let chunk = json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "hi\n"}});
        let done = AgyEvent::Done {
            stop_reason: StopReason::EndTurn,
            usage: None,
        };
        for event in [AgyEvent::Update(&chunk), done] {
            for stream_event in stream.events(&event) {
                collector.process_event(stream_event, &files);
            }
        }
        let (_, result) = collector.finish(&files);
        assert_eq!(
            result.metadata.model,
            crate::stream::ModelName::parse("gemini-4-neon-high")
        );
    }

    #[test]
    fn empty_tool_use_id_never_correlates_in_collector() {
        let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
        let files = FakeFiles(HashMap::new());
        feed(
            &mut collector,
            &files,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"","name":"Read","input":{"file_path":"a.rs"}}]}}"#,
        );
        assert_eq!(collector.pending_invocation_count(), 0);
        let blocks = feed(
            &mut collector,
            &files,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"","content":"hi","is_error":false}]}}"#,
        );
        let [OutputBlock::ToolResult(result)] = blocks.as_slice() else {
            panic!("expected tool result block, got {blocks:?}");
        };
        assert_eq!(result.tool_name, "Unknown");
    }
}
