#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolGroup {
    Core,
    Workers,
    Watches,
    Schedule,
    SendIt,
    Stage,
    Changes,
}

impl ToolGroup {
    pub fn of_tool(name: &str) -> Option<Self> {
        match name {
            "zoom" | "recall" | "read" | "search" | "help" => Some(Self::Core),
            "workers" | "inbox" | "spawn_worker" | "reply" | "close_worker" => Some(Self::Workers),
            "watch" | "watch_list" | "watch_stop" => Some(Self::Watches),
            "schedule" => Some(Self::Schedule),
            "propose_run" | "step_result" => Some(Self::SendIt),
            "stage_add" | "stage_done" => Some(Self::Stage),
            "changes" => Some(Self::Changes),
            _ => None,
        }
    }

    pub fn config_key(self) -> Option<&'static str> {
        match self {
            Self::Core => None,
            Self::Workers => Some("workers"),
            Self::Watches => Some("watches"),
            Self::Schedule => Some("schedule"),
            Self::SendIt => Some("send_it"),
            Self::Stage => Some("stage"),
            Self::Changes => Some("changes"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChatCapabilities {
    pub workers: bool,
    pub watches: bool,
    pub schedule: bool,
    pub send_it: bool,
    pub stage: bool,
    pub changes: bool,
    pub images: bool,
    pub spec_ui: bool,
}

impl Default for ChatCapabilities {
    fn default() -> Self {
        Self {
            workers: true,
            watches: true,
            schedule: true,
            send_it: true,
            stage: true,
            changes: true,
            images: true,
            spec_ui: false,
        }
    }
}

impl ChatCapabilities {
    pub fn group_enabled(&self, group: ToolGroup) -> bool {
        match group {
            ToolGroup::Core => true,
            ToolGroup::Workers => self.workers,
            ToolGroup::Watches => self.watches,
            ToolGroup::Schedule => self.schedule,
            ToolGroup::SendIt => self.send_it,
            ToolGroup::Stage => self.stage,
            ToolGroup::Changes => self.changes,
        }
    }

    pub fn tool_enabled(&self, name: &str) -> bool {
        ToolGroup::of_tool(name).is_some_and(|group| self.group_enabled(group))
    }

    pub fn disabled_reason(&self, name: &str) -> Option<String> {
        let group = ToolGroup::of_tool(name)?;
        if self.group_enabled(group) {
            return None;
        }
        let key = group.config_key()?;
        Some(format!(
            "Tool '{name}' is disabled in config ([chat.capabilities] {key} = false)."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_capabilities_enable_tools_and_images_and_disable_spec_ui() {
        let caps = ChatCapabilities::default();
        assert!(caps.workers);
        assert!(caps.watches);
        assert!(caps.schedule);
        assert!(caps.send_it);
        assert!(caps.stage);
        assert!(caps.changes);
        assert!(caps.images);
        assert!(!caps.spec_ui);
    }

    #[test]
    fn core_memory_and_help_tools_stay_enabled_when_all_optional_groups_are_off() {
        let caps = ChatCapabilities {
            workers: false,
            watches: false,
            schedule: false,
            send_it: false,
            stage: false,
            changes: false,
            images: false,
            spec_ui: false,
        };
        for core in ["zoom", "recall", "read", "search", "help"] {
            assert!(caps.tool_enabled(core), "{core} must stay enabled");
            assert_eq!(caps.disabled_reason(core), None);
        }
        for (optional, key) in [
            ("workers", "workers"),
            ("inbox", "workers"),
            ("spawn_worker", "workers"),
            ("reply", "workers"),
            ("close_worker", "workers"),
            ("watch", "watches"),
            ("watch_list", "watches"),
            ("watch_stop", "watches"),
            ("schedule", "schedule"),
            ("propose_run", "send_it"),
            ("step_result", "send_it"),
            ("stage_add", "stage"),
            ("stage_done", "stage"),
            ("changes", "changes"),
        ] {
            assert!(!caps.tool_enabled(optional), "{optional} must be disabled");
            let reason = caps.disabled_reason(optional).unwrap();
            assert!(reason.contains(optional), "{reason}");
            assert!(reason.contains(key), "{reason}");
        }
        assert!(!caps.tool_enabled("unknown_tool"));
        assert_eq!(caps.disabled_reason("unknown_tool"), None);
    }
}
