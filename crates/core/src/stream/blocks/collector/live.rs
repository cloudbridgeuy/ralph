use crate::chat_thinking::{Thought, ThoughtText};
use crate::stream::{is_main_assistant_line, ContentBlock, StreamEvent};
use serde_json::Value;

use super::{Files, OutputBlock, StreamCollector};

#[derive(Debug, Clone, PartialEq)]
pub enum LiveOutput {
    Blocks(Vec<OutputBlock>),
    Thinking(Thought),
    Restarted,
}

enum Part {
    Block,
    Thinking(Option<ThoughtText>),
}

impl StreamCollector {
    pub fn process_live_line(&mut self, line: &str, files: &dyn Files) -> Vec<LiveOutput> {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return blocks(self.process_plain_line(line, files));
        };
        if value["type"] == "stream_event" {
            return self.process_partial_line(&value, files);
        }
        let first_event = self.events.len();
        let output = self.process_whole_line(line, value, files);
        self.show_partial(output, first_event, files)
    }

    fn process_whole_line(
        &mut self,
        line: &str,
        mut value: Value,
        files: &dyn Files,
    ) -> Vec<LiveOutput> {
        if value.get("type").and_then(Value::as_str) != Some("assistant") {
            return blocks(self.process_plain_line(line, files));
        }
        let Some(content) = value
            .pointer_mut("/message/content")
            .and_then(Value::as_array_mut)
        else {
            return blocks(self.process_plain_line(line, files));
        };
        let mut parts = Vec::new();
        let mut ordinary = Vec::new();
        let mut has_thinking = false;
        for block in std::mem::take(content) {
            match block.get("type").and_then(Value::as_str) {
                Some("thinking") => {
                    has_thinking = true;
                    match block.get("thinking").and_then(Value::as_str) {
                        Some(text) => parts.push(Part::Thinking(ThoughtText::parse(text))),
                        None => {
                            parts.push(Part::Block);
                            ordinary.push(serde_json::json!({"type": "thinking"}));
                        }
                    }
                }
                Some("redacted_thinking") => has_thinking = true,
                _ => {
                    parts.push(Part::Block);
                    ordinary.push(block);
                }
            }
        }
        if !has_thinking {
            return blocks(self.process_plain_line(line, files));
        }
        *content = ordinary;
        let sanitized = value.to_string();
        if !is_main_assistant_line(line) {
            return blocks(self.process_plain_line(&sanitized, files));
        }
        let Ok(StreamEvent::Assistant(assistant)) = serde_json::from_value::<StreamEvent>(value)
        else {
            return blocks(self.process_plain_line(&sanitized, files));
        };
        if !parts
            .iter()
            .any(|part| matches!(part, Part::Thinking(Some(_))))
        {
            if assistant.message.content.is_empty() {
                self.events.push(StreamEvent::Assistant(assistant));
                return Vec::new();
            }
            return blocks(self.process_event(StreamEvent::Assistant(assistant), files));
        }
        let mut output = blocks(self.flush_pending_chunks(files));
        let start = self.output_blocks.len();
        self.streamed_len = start;
        let mut remaining = assistant.message.content.iter().cloned();
        let mut segment = StreamEvent::Assistant(assistant.clone());
        let mut pending = Vec::new();
        for part in parts {
            match part {
                Part::Block => pending.extend(remaining.next()),
                Part::Thinking(Some(text)) => {
                    self.process_live_blocks(&mut segment, &mut pending, files, &mut output);
                    output.extend(blocks(self.flush_streamed_from(files, start)));
                    output.push(LiveOutput::Thinking(Thought::Chunk(text)));
                    output.push(LiveOutput::Thinking(Thought::End));
                }
                Part::Thinking(None) => {}
            }
        }
        self.process_live_blocks(&mut segment, &mut pending, files, &mut output);
        output.extend(blocks(self.flush_streamed_from(files, start)));
        self.events.push(StreamEvent::Assistant(assistant));
        output
    }

    fn process_live_blocks(
        &mut self,
        segment: &mut StreamEvent,
        pending: &mut Vec<ContentBlock>,
        files: &dyn Files,
        output: &mut Vec<LiveOutput>,
    ) {
        if pending.is_empty() {
            return;
        }
        let StreamEvent::Assistant(assistant) = segment else {
            return;
        };
        assistant.message.content = std::mem::take(pending);
        output.extend(blocks(self.process_event_ref(segment, files)));
    }
}

pub(super) fn only_blocks(output: Vec<LiveOutput>) -> Vec<OutputBlock> {
    output
        .into_iter()
        .filter_map(|output| match output {
            LiveOutput::Blocks(blocks) => Some(blocks),
            LiveOutput::Thinking(_) | LiveOutput::Restarted => None,
        })
        .flatten()
        .collect()
}

pub(super) fn blocks(blocks: Vec<OutputBlock>) -> Vec<LiveOutput> {
    if blocks.is_empty() {
        Vec::new()
    } else {
        vec![LiveOutput::Blocks(blocks)]
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::{Files, OutputBlock, StreamCollector, VerboseToolsConfig};
    use super::LiveOutput;
    use crate::chat_thinking::{Thought, ThoughtText};
    use crate::stream::blocks::{extract_response_text, ImageFile};
    use crate::stream::StreamEvent;

    struct EmptyFiles;

    impl Files for EmptyFiles {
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

    #[test]
    fn mixed_thinking_keeps_reply_tools_and_usage_once() {
        let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
        let line = r#"{"type":"assistant","message":{"id":"m1","usage":{"input_tokens":12,"output_tokens":3},"content":[{"type":"text","text":"answer"},{"type":"thinking","thinking":"private"},{"type":"redacted_thinking","data":"secret"},{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"a.rs"}}]}}"#;
        let blocks = collector.process_line(line, &EmptyFiles);
        assert!(blocks
            .iter()
            .any(|block| matches!(block, OutputBlock::ToolInvocation(_))));
        assert_eq!(
            collector
                .events
                .iter()
                .filter(|event| matches!(event, StreamEvent::Assistant(_)))
                .count(),
            1
        );
        collector.process_line(r#"{"type":"result","subtype":"success","usage":{"input_tokens":12,"output_tokens":3}}"#, &EmptyFiles);
        let (_, result) = collector.finish(&EmptyFiles);
        assert_eq!(result.unreadable_lines, 0);
        assert_eq!(
            extract_response_text(&result.output_blocks).as_deref(),
            Some("answer")
        );
        assert_eq!(
            result
                .costs
                .usage
                .map(|usage| (usage.input_tokens, usage.output_tokens)),
            Some((12, 3))
        );
        assert!(!format!("{:?}", result.output_blocks).contains("private"));
    }

    #[test]
    fn empty_signed_thought_then_same_id_text_is_readable() {
        let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
        for estimate in [50, 150, 238] {
            let line = format!(
                r#"{{"type":"system","subtype":"thinking_tokens","estimated_tokens":{estimate}}}"#
            );
            assert!(collector.process_line(&line, &EmptyFiles).is_empty());
        }
        let empty = r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"thinking","thinking":"","signature":"synthetic"}]}}"#;
        assert!(collector.process_line(empty, &EmptyFiles).is_empty());
        let text = r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"123"}]}}"#;
        collector.process_line(text, &EmptyFiles);
        collector.process_line(r#"{"type":"result","subtype":"success","usage":{"input_tokens":2,"output_tokens":206}}"#, &EmptyFiles);
        let (_, result) = collector.finish(&EmptyFiles);
        assert_eq!(result.unreadable_lines, 0);
        assert_eq!(
            extract_response_text(&result.output_blocks).as_deref(),
            Some("123")
        );
        assert!(!result
            .output_blocks
            .iter()
            .any(|block| matches!(block, OutputBlock::Separator)));
        assert_eq!(
            result
                .costs
                .usage
                .map(|usage| (usage.input_tokens, usage.output_tokens)),
            Some((2, 206))
        );
    }

    #[test]
    fn thinking_live_outputs_follow_text_and_precede_tools() {
        let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
        let line = r#"{"type":"assistant","message":{"id":"m","content":[{"type":"text","text":"answer"},{"type":"thinking","thinking":"private","signature":"signed"},{"type":"tool_use","id":"t","name":"Read","input":{"file_path":"a"}}]}}"#;
        let output = collector.process_live_line(line, &EmptyFiles);
        assert!(matches!(
            output.as_slice(),
            [
                LiveOutput::Blocks(_),
                LiveOutput::Thinking(Thought::Chunk(_)),
                LiveOutput::Thinking(Thought::End),
                LiveOutput::Blocks(_)
            ]
        ));
        assert_eq!(
            output.get(1),
            ThoughtText::parse("private")
                .map(|text| LiveOutput::Thinking(Thought::Chunk(text)))
                .as_ref()
        );
        let empty = r#"{"type":"assistant","message":{"id":"m","content":[{"type":"thinking","thinking":"","signature":"signed"}]}}"#;
        assert!(collector.process_live_line(empty, &EmptyFiles).is_empty());
    }

    #[test]
    fn thinking_between_text_fragments_keeps_response_text() {
        let mut ordinary = StreamCollector::new(true, VerboseToolsConfig::default());
        ordinary.process_line(
            r#"{"type":"assistant","message":{"id":"m","content":[{"type":"text","text":"sunlight"}]}}"#,
            &EmptyFiles,
        );
        let (_, ordinary) = ordinary.finish(&EmptyFiles);
        let mut mixed = StreamCollector::new(true, VerboseToolsConfig::default());
        mixed.process_live_line(
            r#"{"type":"assistant","message":{"id":"m","content":[{"type":"text","text":"sun"},{"type":"thinking","thinking":"private"},{"type":"text","text":"light"}]}}"#,
            &EmptyFiles,
        );
        let (_, mixed) = mixed.finish(&EmptyFiles);
        assert_eq!(
            extract_response_text(&ordinary.output_blocks).as_deref(),
            Some("sunlight")
        );
        assert_eq!(
            extract_response_text(&mixed.output_blocks),
            extract_response_text(&ordinary.output_blocks)
        );
    }

    #[test]
    fn thinking_nested_and_invalid_blocks_do_not_leak() {
        let mut collector = StreamCollector::new(true, VerboseToolsConfig::default());
        let nested = r#"{"type":"assistant","parent_tool_use_id":"t","message":{"content":[{"type":"thinking","thinking":"private"}]}}"#;
        assert!(collector.process_live_line(nested, &EmptyFiles).is_empty());
        let malformed = r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"private","signature":"signed"},{"type":"text","text":4}]}}"#;
        assert!(collector
            .process_live_line(malformed, &EmptyFiles)
            .is_empty());
        let errors = format!("{:?}", collector.parse_errors());
        assert!(!errors.contains("private"));
        assert!(!errors.contains("signed"));
        assert_eq!(collector.parse_errors().len(), 1);
    }
}
