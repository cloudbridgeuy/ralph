use serde_json::Value;

use super::{text_blocks, Files, LiveOutput, OutputBlock, StreamCollector};
use crate::chunk::{split_lines_preserve_trailing, ParsedChunk, StreamingChunkBuffer};
use crate::stream::blocks::BlockCutter;
use crate::stream::{AssistantEvent, MessageId, StreamEvent};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Partial {
    message_id: Option<MessageId>,
    confirmed: bool,
    separator_due: bool,
    cutter: BlockCutter,
    printed: Vec<String>,
    matched: usize,
}

#[derive(Default)]
struct Fresh {
    restarted: bool,
    pieces: Vec<String>,
}

impl Partial {
    fn enter(&mut self, id: Option<MessageId>) {
        if id == self.message_id {
            return;
        }
        self.separator_due |= self.confirmed && self.message_id.is_some();
        self.confirmed = false;
        self.message_id = id;
        self.cutter = BlockCutter::default();
        self.matched = 0;
    }

    fn push(&mut self, delta: &str) -> Fresh {
        let pieces = self.cutter.push(delta);
        self.compare(pieces)
    }

    fn confirm(&mut self, text: &str) -> Fresh {
        let mut cutter = BlockCutter::default();
        let mut pieces = cutter.push(text);
        pieces.extend(cutter.finish());
        self.cutter = BlockCutter::default();
        self.matched = 0;
        let mut fresh = self.compare(pieces);
        if self.matched < self.printed.len() {
            fresh = self.restart();
        }
        self.printed.clear();
        self.matched = 0;
        fresh
    }

    fn compare(&mut self, pieces: Vec<String>) -> Fresh {
        let mut fresh = Fresh::default();
        for piece in pieces {
            let printed = self.printed.get(self.matched);
            if printed != Some(&piece) {
                if printed.is_some() {
                    fresh = self.restart();
                }
                fresh.pieces.push(piece.clone());
                self.printed.push(piece);
            }
            self.matched += 1;
        }
        fresh
    }

    fn restart(&mut self) -> Fresh {
        self.printed.truncate(self.matched);
        Fresh {
            restarted: true,
            pieces: self.printed.clone(),
        }
    }

    fn show_fresh(&mut self, fresh: &Fresh, files: &dyn Files) -> Vec<LiveOutput> {
        let blocks = fresh.pieces.iter().flat_map(|p| piece_blocks(p, files));
        let mut shown = Vec::new();
        shown.extend(fresh.restarted.then_some(LiveOutput::Restarted));
        shown.extend(self.show(blocks.collect()));
        shown
    }

    fn show(&mut self, mut blocks: Vec<OutputBlock>) -> Vec<LiveOutput> {
        if blocks.is_empty() {
            return Vec::new();
        }
        if std::mem::take(&mut self.separator_due) {
            blocks.insert(0, OutputBlock::separator());
        }
        vec![LiveOutput::Blocks(blocks)]
    }

    fn show_assistant(
        &mut self,
        assistant: &AssistantEvent,
        output: Vec<LiveOutput>,
        files: &dyn Files,
    ) -> Vec<LiveOutput> {
        self.enter(assistant.message.id.clone());
        let mut shown = Vec::new();
        for part in output {
            match part {
                LiveOutput::Blocks(blocks) => shown.extend(self.show(blocks)),
                thinking => shown.push(thinking),
            }
        }
        let text = assistant.extract_text();
        if !text.is_empty() {
            let fresh = self.confirm(&text);
            shown.extend(self.show_fresh(&fresh, files));
        }
        self.confirmed |= !assistant.message.content.is_empty();
        shown
    }

    pub(super) fn finish(mut self, files: &dyn Files) -> (Vec<LiveOutput>, Vec<OutputBlock>) {
        let mut tail = std::mem::take(&mut self.cutter).finish();
        let printed = self.printed.get(self.matched);
        tail = tail.filter(|tail| !printed.is_some_and(|piece| piece.starts_with(tail)));
        let fresh = self.compare(tail.into_iter().collect());
        let shown = self.show_fresh(&fresh, files);
        let unconfirmed = self.printed.iter().flat_map(|p| piece_blocks(p, files));
        (shown, unconfirmed.collect())
    }
}

fn piece_blocks(piece: &str, files: &dyn Files) -> Vec<OutputBlock> {
    let mut buffer = StreamingChunkBuffer::with_prose_threshold(usize::MAX);
    let mut chunks: Vec<_> = split_lines_preserve_trailing(piece)
        .flat_map(|line| buffer.process_line(line))
        .collect();
    chunks.extend(buffer.finish());
    chunk_blocks(chunks, files)
}

fn chunk_blocks(chunks: Vec<ParsedChunk>, files: &dyn Files) -> Vec<OutputBlock> {
    chunks
        .into_iter()
        .flat_map(|chunk| text_blocks(chunk, files))
        .map(OutputBlock::Text)
        .collect()
}

fn without_text(output: LiveOutput) -> LiveOutput {
    match output {
        LiveOutput::Blocks(mut blocks) => {
            blocks.retain(|block| !matches!(block, OutputBlock::Text(_) | OutputBlock::Separator));
            LiveOutput::Blocks(blocks)
        }
        thinking => thinking,
    }
}

impl StreamCollector {
    pub(super) fn process_partial_line(
        &mut self,
        line: &Value,
        files: &dyn Files,
    ) -> Vec<LiveOutput> {
        if !line["parent_tool_use_id"].is_null() {
            return Vec::new();
        }
        let held = match self.partial {
            Some(_) => Vec::new(),
            None => chunk_blocks(self.chunk_buffer.clone().finish(), files),
        };
        let partial = self.partial.get_or_insert_with(|| Partial {
            message_id: self.current_message_id.clone(),
            confirmed: true,
            ..Partial::default()
        });
        let mut shown = partial.show(held);
        let event = &line["event"];
        match event["type"].as_str() {
            Some("message_start") => {
                partial.enter(event["message"]["id"].as_str().and_then(MessageId::parse));
            }
            Some("content_block_delta") => {
                let fresh = partial.push(event["delta"]["text"].as_str().unwrap_or_default());
                shown.extend(partial.show_fresh(&fresh, files));
            }
            _ => {}
        }
        shown
    }

    pub(super) fn show_partial(
        &mut self,
        output: Vec<LiveOutput>,
        first_event: usize,
        files: &dyn Files,
    ) -> Vec<LiveOutput> {
        let Some(partial) = self.partial.as_mut() else {
            return output;
        };
        let output = output.into_iter().map(without_text);
        match self.events.get(first_event) {
            Some(StreamEvent::Assistant(assistant)) => {
                partial.show_assistant(assistant, output.collect(), files)
            }
            _ => output
                .filter(|part| !matches!(part, LiveOutput::Blocks(blocks) if blocks.is_empty()))
                .collect(),
        }
    }
}
