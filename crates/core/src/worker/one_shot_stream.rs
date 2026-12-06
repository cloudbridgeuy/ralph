use super::{ExecStream, PrintStream};
use crate::stream::blocks::StreamProcessorResult;

pub enum OneShotStream {
    Codex(Box<ExecStream>),
    Cursor(PrintStream),
}

impl OneShotStream {
    pub fn observe(&mut self, line: &str) {
        match self {
            Self::Codex(stream) => stream.observe(line),
            Self::Cursor(stream) => stream.observe(line),
        }
    }

    pub fn finish(self) -> (StreamProcessorResult, Option<String>) {
        match self {
            Self::Codex(stream) => stream.finish(),
            Self::Cursor(stream) => stream.finish(),
        }
    }
}
