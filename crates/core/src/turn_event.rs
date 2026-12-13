use crate::chat_thinking::Thought;
use crate::stream::blocks::OutputBlock;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Wait {
    Response,
    Memory,
    Thinking,
    Tool,
    Subagent { count: usize },
}

impl Wait {
    pub fn after_gap(pending_tools: usize, pending_subagents: usize) -> Wait {
        if pending_subagents > 0 {
            Wait::Subagent {
                count: pending_subagents,
            }
        } else if pending_tools > 0 {
            Wait::Tool
        } else {
            Wait::Thinking
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum TurnEvent {
    Rule,
    Warning(String),
    Busy(Wait),
    Resume(Wait),
    Idle,
    Blocks(Vec<OutputBlock>),
    Stderr(String),
    Thinking(Thought),
}

pub trait TurnSink: Send + Sync {
    fn emit(&self, event: TurnEvent);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gap_with_no_pending_tool_is_thinking() {
        assert_eq!(Wait::after_gap(0, 0), Wait::Thinking);
    }

    #[test]
    fn a_gap_with_a_pending_tool_is_a_tool_wait() {
        assert_eq!(Wait::after_gap(2, 0), Wait::Tool);
    }

    #[test]
    fn a_gap_with_a_pending_subagent_is_a_subagent_wait() {
        assert_eq!(Wait::after_gap(1, 1), Wait::Subagent { count: 1 });
        assert_eq!(Wait::after_gap(2, 2), Wait::Subagent { count: 2 });
    }

    #[test]
    fn turn_events_round_trip_through_json() {
        let events = [
            TurnEvent::Rule,
            TurnEvent::Busy(Wait::Memory),
            TurnEvent::Resume(Wait::Tool),
            TurnEvent::Resume(Wait::Subagent { count: 2 }),
            TurnEvent::Blocks(Vec::new()),
            TurnEvent::Stderr("x".into()),
        ];
        for event in events {
            let json = serde_json::to_string(&event).unwrap();
            assert_eq!(serde_json::from_str::<TurnEvent>(&json).unwrap(), event);
        }
    }
}
