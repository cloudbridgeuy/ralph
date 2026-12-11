use regex::{Regex, RegexBuilder};
use serde_json::Value;

use super::rows::is_range;
use super::{span, Ink, Span};
use crate::chat_memory::SERVER_NAME;
use crate::stream::{ToolInvocation, ToolName};

const TOGETHER: char = ' ';
const APART: char = '\t';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryTool {
    Recall,
    Zoom,
    Search,
    Read,
}

impl MemoryTool {
    pub fn from_tool_name(name: &ToolName) -> Option<Self> {
        let ToolName::Mcp { server, tool } = name else {
            return None;
        };
        if server != SERVER_NAME {
            return None;
        }
        match tool.as_str() {
            "recall" => Some(Self::Recall),
            "zoom" => Some(Self::Zoom),
            "search" => Some(Self::Search),
            "read" => Some(Self::Read),
            _ => None,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::from_tool_name(&ToolName::parse_wire(name))
    }

    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Recall => "Recall",
            Self::Zoom => "Zoom",
            Self::Search => "Search",
            Self::Read => "Read",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryCall {
    pub tool: MemoryTool,
    pub query: String,
    pub apart: bool,
}

impl MemoryCall {
    pub fn from_invocation(invocation: &ToolInvocation) -> Option<Self> {
        let tool = MemoryTool::from_tool_name(&invocation.name)?;
        Some(Self {
            tool,
            query: query(tool, &invocation.input),
            apart: false,
        })
    }

    pub fn from_result_name(name: &str) -> Option<Self> {
        let (tool, query) = name.split_once([TOGETHER, APART]).unwrap_or((name, ""));
        Some(Self {
            tool: MemoryTool::from_name(tool)?,
            query: query.to_string(),
            apart: name.contains(APART),
        })
    }

    pub fn result_name(&self, tool_name: &str) -> String {
        let gap = if self.apart { APART } else { TOGETHER };
        format!("{tool_name}{gap}{}", self.query)
    }

    pub(super) fn zooms_on_one_message(&self) -> bool {
        self.tool == MemoryTool::Zoom && !is_range(&self.query)
    }

    pub(super) fn matcher(&self) -> Option<Regex> {
        let inside = |mark: char| {
            let rest = self.query.strip_prefix(mark)?;
            rest.rfind(mark).map(|end| &rest[..end])
        };
        let pattern = match self.tool {
            MemoryTool::Recall => inside('/')?.to_string(),
            MemoryTool::Search => inside('"')?
                .split(|c: char| !c.is_alphanumeric())
                .filter(|word| !word.is_empty())
                .map(regex::escape)
                .collect::<Vec<_>>()
                .join("|"),
            MemoryTool::Zoom | MemoryTool::Read => return None,
        };
        RegexBuilder::new(&pattern)
            .case_insensitive(true)
            .build()
            .ok()
    }

    pub(super) fn query_spans(&self) -> Vec<Span> {
        match self.tool {
            MemoryTool::Zoom | MemoryTool::Read => {
                let end = self.query.find(' ').unwrap_or(self.query.len());
                vec![
                    span(Ink::Id, &self.query[..end]),
                    span(Ink::Args, &self.query[end..]),
                ]
            }
            MemoryTool::Recall | MemoryTool::Search => vec![span(Ink::Args, &self.query)],
        }
    }
}

pub(super) fn one_line(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn query(tool: MemoryTool, input: &Value) -> String {
    let arg = |key: &str| match input.get(key)? {
        Value::Null => None,
        Value::String(text) => Some(one_line(text)).filter(|text| !text.is_empty()),
        other => Some(other.to_string()),
    };
    let id = || arg("id").map(|id| format!("#{}", id.trim_start_matches('#')));
    let tagged = |key: &str| arg(key).map(|value| format!("{key}:{value}"));
    let day = |key: &str| {
        arg(key).map(|at| {
            let dated = at.as_bytes().get(4) == Some(&b'-');
            let shown = at.get(5..10).filter(|_| dated).unwrap_or(&at);
            format!("{key} {shown}")
        })
    };
    let next_page = || arg("cursor").map(|_| "next page".to_string());
    let parts = match tool {
        MemoryTool::Recall => vec![
            arg("pattern").map(|pattern| format!("/{pattern}/")),
            tagged("thread"),
        ],
        MemoryTool::Zoom => vec![id()],
        MemoryTool::Search => vec![
            arg("query").map(|text| format!("\"{text}\"")),
            tagged("role"),
            tagged("tag"),
            day("since"),
            day("until"),
            tagged("limit"),
            tagged("thread"),
            next_page(),
        ],
        MemoryTool::Read => vec![id(), arg("mode"), tagged("budget"), next_page()],
    };
    parts.into_iter().flatten().collect::<Vec<_>>().join("  ")
}
