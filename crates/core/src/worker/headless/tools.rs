mod acp;
mod claude;
mod codex;
mod cursor;

pub use acp::acp_tool_signals;
pub use claude::claude_tool_signals;
pub use codex::codex_tool_signals;
pub use cursor::cursor_tool_signals;

use crate::stream::{ToolCallId, ToolName};
use std::collections::BTreeMap;

const LABEL_LIMIT: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolSignal {
    Started {
        id: ToolCallId,
        name: ToolName,
        at: u64,
    },
    Ended {
        id: ToolCallId,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolsInFlight {
    open: BTreeMap<ToolCallId, (ToolName, u64)>,
}

impl ToolsInFlight {
    pub fn apply(mut self, signal: ToolSignal) -> Self {
        match signal {
            ToolSignal::Started { id, name, at } => {
                self.open.entry(id).or_insert((name, at));
            }
            ToolSignal::Ended { id } => {
                self.open.remove(&id);
            }
        }
        self
    }

    pub fn reset(self) -> Self {
        Self::default()
    }

    pub fn mark(&self) -> Option<ToolMark> {
        self.open
            .values()
            .enumerate()
            .min_by_key(|(order, (_, since))| (*since, *order))
            .map(|(_, (name, since))| ToolMark {
                since: *since,
                others: self.open.len() - 1,
                name: name.clone(),
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolMark {
    pub since: u64,
    pub others: usize,
    pub name: ToolName,
}

impl ToolMark {
    pub fn render(&self) -> String {
        format!("{} {} {}\n", self.since, self.others, self.label())
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut fields = text.lines().next()?.splitn(3, ' ');
        let since = fields.next()?.parse().ok()?;
        let others = fields.next()?.parse().ok()?;
        let label = fields.next().filter(|label| !label.is_empty())?;
        Some(Self {
            since,
            others,
            name: ToolName::parse_wire(label),
        })
    }

    pub fn label(&self) -> String {
        let flat: String = self
            .name
            .as_wire_name()
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let label: String = flat.trim().chars().take(LABEL_LIMIT).collect();
        if label.is_empty() {
            "?".to_string()
        } else {
            label
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(raw: &str) -> ToolCallId {
        ToolCallId::parse(raw).unwrap()
    }

    fn started(raw: &str, name: &str, at: u64) -> ToolSignal {
        ToolSignal::Started {
            id: id(raw),
            name: ToolName::parse_wire(name),
            at,
        }
    }

    fn ended(raw: &str) -> ToolSignal {
        ToolSignal::Ended { id: id(raw) }
    }

    fn feed(signals: Vec<ToolSignal>) -> ToolsInFlight {
        signals
            .into_iter()
            .fold(ToolsInFlight::default(), ToolsInFlight::apply)
    }

    fn mark(since: u64, others: usize, name: &str) -> Option<ToolMark> {
        Some(ToolMark {
            since,
            others,
            name: ToolName::parse_wire(name),
        })
    }

    #[test]
    fn a_started_tool_is_marked_from_its_start() {
        assert_eq!(
            feed(vec![started("a", "Bash", 10)]).mark(),
            mark(10, 0, "Bash")
        );
    }

    #[test]
    fn duplicate_started_preserves_original_since() {
        let tools = feed(vec![started("a", "Bash", 10), started("a", "Other", 30)]);
        assert_eq!(tools.mark(), mark(10, 0, "Bash"));
    }

    #[test]
    fn nested_tools_report_the_oldest() {
        let tools = feed(vec![started("b", "Task", 5), started("a", "Bash", 9)]);
        assert_eq!(tools.mark(), mark(5, 1, "Task"));
        assert_eq!(tools.apply(ended("b")).mark(), mark(9, 0, "Bash"));
    }

    #[test]
    fn equal_starts_pick_the_smallest_id() {
        let tools = feed(vec![started("b", "Read", 5), started("a", "Bash", 5)]);
        assert_eq!(tools.mark(), mark(5, 1, "Bash"));
    }

    #[test]
    fn ended_unknown_id_is_ignored() {
        let tools = feed(vec![started("a", "Bash", 10), ended("z")]);
        assert_eq!(tools.mark(), mark(10, 0, "Bash"));
    }

    #[test]
    fn reset_closes_every_tool() {
        let tools = feed(vec![started("a", "Bash", 10), started("b", "Read", 11)]);
        assert_eq!(tools.reset().mark(), None);
    }

    #[test]
    fn tool_mark_round_trips() {
        let tool = mark(42, 2, "mcp__ralph-worker__report").unwrap();
        assert_eq!(tool.render(), "42 2 mcp__ralph-worker__report\n");
        assert_eq!(ToolMark::parse(&tool.render()), Some(tool));
    }

    #[test]
    fn tool_mark_survives_spaces_and_newlines() {
        let tool = mark(7, 0, "Read\nfile\t now").unwrap();
        assert_eq!(tool.render(), "7 0 Read file  now\n");
        assert_eq!(
            ToolMark::parse(&tool.render()),
            mark(7, 0, "Read file  now")
        );
    }

    #[test]
    fn tool_mark_label_is_cut_and_never_empty() {
        let long = "x".repeat(200);
        let rendered = mark(1, 0, &long).unwrap().render();
        assert_eq!(rendered.trim_end().len(), "1 0 ".len() + LABEL_LIMIT);
        assert_eq!(mark(1, 0, "\n\n").unwrap().render(), "1 0 ?\n");
    }

    #[test]
    fn malformed_tool_marks_do_not_parse() {
        for text in ["", "x 0 Bash", "1 x Bash", "1 0", "1 0 "] {
            assert_eq!(ToolMark::parse(text), None, "{text:?}");
        }
    }
}
