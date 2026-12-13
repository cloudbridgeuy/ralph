use crate::worker::{AgentProcess, OwnerRecord};
use serde::{Deserialize, Serialize};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessStart(u64);

impl ProcessStart {
    pub fn from_timeval(seconds: u64, microseconds: u64) -> Self {
        Self(
            seconds
                .saturating_mul(1_000_000)
                .saturating_add(microseconds),
        )
    }

    pub fn from_proc_stat(stat: &str) -> Option<Self> {
        let (_, after_command) = stat.rsplit_once(')')?;
        after_command
            .split_ascii_whitespace()
            .nth(19)
            .and_then(Self::parse)
    }

    fn parse(text: &str) -> Option<Self> {
        text.parse().ok().map(Self)
    }
}

impl AgentProcess {
    pub fn unless_reused(
        self,
        recorded: Option<ProcessStart>,
        current: Option<ProcessStart>,
    ) -> Self {
        match recorded.zip(current) {
            Some((recorded, current)) if recorded != current => Self::Dead,
            _ => self,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentPidRecord {
    Recorded {
        pid: AgentPid,
        started: Option<ProcessStart>,
    },
    Cleared,
}

impl AgentPidRecord {
    pub fn parse(text: &str) -> Self {
        Self::recorded(text).unwrap_or(Self::Cleared)
    }

    fn recorded(text: &str) -> Option<Self> {
        let (pid, started) = match text.split_once(' ') {
            Some((pid, started)) => (pid, Some(ProcessStart::parse(started)?)),
            None => (text, None),
        };
        let pid = AgentPid::parse(pid)?;
        Some(Self::Recorded { pid, started })
    }

    pub fn render(self) -> String {
        match self {
            Self::Recorded {
                pid,
                started: Some(ProcessStart(started)),
            } => format!("{} {started}", pid.get()),
            Self::Recorded { pid, started: None } => pid.get().to_string(),
            Self::Cleared => String::new(),
        }
    }
}

pub fn observed_agent_record(owner_text: Option<&str>, pid_text: Option<&str>) -> AgentPidRecord {
    let owned = owner_text
        .and_then(OwnerRecord::parse)
        .map(|record| record.agent_pid_record());
    match owned {
        Some(recorded @ AgentPidRecord::Recorded { .. }) => recorded,
        Some(AgentPidRecord::Cleared) | None => {
            pid_text.map_or(AgentPidRecord::Cleared, AgentPidRecord::parse)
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
        for text in ["", "41", "41 7"] {
            assert_eq!(AgentPidRecord::parse(text).render(), text);
        }
        for text in ["41 ", "41 x", "41 7 8", "0 7"] {
            assert_eq!(AgentPidRecord::parse(text), AgentPidRecord::Cleared);
        }
    }

    #[test]
    fn only_two_known_and_different_starts_mean_a_reused_pid() {
        use AgentProcess::{Dead, Running, Unknown};
        let [first, second] = [1, 2].map(|at| Some(ProcessStart(at)));
        for process in [Running, Unknown, Dead] {
            assert_eq!(process.unless_reused(first, second), Dead);
            for (recorded, current) in [(first, first), (first, None), (None, second)] {
                assert_eq!(process.unless_reused(recorded, current), process);
            }
        }
    }

    #[test]
    fn the_start_is_stat_field_22_after_a_command_with_spaces_and_parens() {
        let head = "7 (a) b (c)) S 1 7 7 0 -1 4194304 1 0 0 0 0 0 0 0 20 0 1 0";
        assert_eq!(
            ProcessStart::from_proc_stat(&format!("{head} 8812 99 0\n")),
            ProcessStart::parse("8812")
        );
        assert_eq!(ProcessStart::from_proc_stat(head), None);
        assert_eq!(ProcessStart::from_proc_stat("7 comm S 1"), None);
    }

    #[test]
    fn observed_agent_record_prefers_owner_then_pid_file() {
        let owned =
            r#"{"chat_pid":1,"chat_start":"x","group":42,"group_start":"y","agent_start":9}"#;
        let placeholder = r#"{"chat_pid":1,"chat_start":"x","group":1,"group_start":"x"}"#;
        assert_eq!(
            observed_agent_record(Some(owned), Some("99 7")),
            AgentPidRecord::parse("42 9")
        );
        assert_eq!(
            observed_agent_record(Some(placeholder), Some("99 7")),
            AgentPidRecord::parse("99 7")
        );
        assert_eq!(
            observed_agent_record(None, Some("99")),
            AgentPidRecord::parse("99")
        );
        assert_eq!(
            observed_agent_record(Some("not-json"), Some("99")),
            AgentPidRecord::parse("99")
        );
        assert_eq!(
            observed_agent_record(Some(placeholder), None),
            AgentPidRecord::Cleared
        );
    }
}
