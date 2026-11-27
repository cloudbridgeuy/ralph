use std::path::{Path, PathBuf};

pub const AGENT_PID_DIR: &str = "agent-pid";

pub fn agent_pid_path(store: &Path, id: &str) -> PathBuf {
    store.join(AGENT_PID_DIR).join(id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentPid(u32);

impl AgentPid {
    pub fn new(pid: u32) -> Option<Self> {
        i32::try_from(pid)
            .is_ok_and(|pid| pid > 0)
            .then_some(Self(pid))
    }

    pub fn parse(text: &str) -> Option<Self> {
        text.parse().ok().and_then(Self::new)
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentPidRecord {
    Recorded { pid: AgentPid },
    Cleared,
}

impl AgentPidRecord {
    pub fn parse(text: &str) -> Self {
        AgentPid::parse(text).map_or(Self::Cleared, |pid| Self::Recorded { pid })
    }

    pub fn render(self) -> String {
        match self {
            Self::Recorded { pid } => pid.get().to_string(),
            Self::Cleared => String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_positive_pid_t_is_an_agent_pid() {
        for text in ["", "0", "-1", "x", "12 ", "2147483648"] {
            assert_eq!(AgentPid::parse(text), None, "{text:?}");
            assert_eq!(AgentPidRecord::parse(text), AgentPidRecord::Cleared);
        }
        assert_eq!(
            AgentPid::parse("2147483647").map(AgentPid::get),
            Some(2147483647)
        );
        for text in ["", "41"] {
            assert_eq!(AgentPidRecord::parse(text).render(), text);
        }
    }
}
