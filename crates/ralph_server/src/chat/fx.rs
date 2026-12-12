use crate::acp_worker::live::{AcpLive, LiveLaunch, PermissionPolicy, SystemPrompt};
use crate::chat::acp::{spinner_config, AcpChatSession};
use crate::chat::backend::{ChatBackend, ChatLaunch, ChatSession, TurnIo};
use crate::config::FxChat;
use crate::subprocess::SubprocessError;
use agent_client_protocol::schema::v1::McpServer;
use ralph_core::chat_backend::{Caps, FX_CHAT};
use ralph_core::chat_tools::ToolPolicy;
use ralph_core::claude_md::append_claude_md;
use ralph_core::worker::PermissionMode;
use std::io;
use std::path::PathBuf;

pub struct FxSlot {
    pub cwd: PathBuf,
    pub selection: FxChat,
    pub permissions: PermissionMode,
    pub servers: Vec<McpServer>,
    pub policy: ToolPolicy,
    pub claude_md: String,
}

impl ChatBackend for FxSlot {
    fn capabilities(&self) -> Caps {
        FX_CHAT
    }

    fn spawn(
        &self,
        launch: &ChatLaunch,
        io: &TurnIo,
    ) -> Result<Box<dyn ChatSession>, SubprocessError> {
        let system = SystemPrompt::parse(&append_claude_md(launch.system, &self.claude_md))
            .map_err(|message| SubprocessError::SpawnFailed(io::Error::other(message)))?;
        let live = AcpLive::open(LiveLaunch::Fx {
            cwd: &self.cwd,
            selection: &self.selection,
            system,
            servers: self.servers.clone(),
            policy: PermissionPolicy::Chat(self.policy.clone()),
        })
        .map_err(|message| SubprocessError::SpawnFailed(io::Error::other(message)))?;
        Ok(Box::new(AcpChatSession::new(
            Some(live),
            spinner_config("fx", io),
            self.permissions,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_tools::chat_tool_policy;
    use ralph_core::turn_event::{TurnEvent, TurnSink};
    use std::path::Path;
    use std::sync::Arc;

    struct Quiet;

    impl TurnSink for Quiet {
        fn emit(&self, _: TurnEvent) {}
    }

    #[test]
    fn fx_slot_rejects_empty_system_before_starting_a_process() {
        let slot = FxSlot {
            cwd: PathBuf::from("/tmp"),
            selection: FxChat::default(),
            permissions: PermissionMode::Ask,
            servers: vec![],
            policy: chat_tool_policy([]),
            claude_md: String::new(),
        };
        let io = TurnIo {
            sink: Arc::new(Quiet),
            gate: None,
            show_tools: false,
            terminated: || false,
        };
        let launch = ChatLaunch {
            store_dir: Path::new("/tmp"),
            system: "\u{1}",
        };
        assert_eq!(slot.capabilities(), FX_CHAT);
        assert!(slot.spawn(&launch, &io).is_err());
    }
}
