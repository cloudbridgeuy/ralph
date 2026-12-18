use crate::acp_worker::live::{AcpLive, LiveLaunch, SystemPrompt};
use crate::chat::acp::{spinner_config, AcpChatSession};
use crate::chat::agy::{
    parse_claude_mcp, ClaudeMcpServer, ClaudeStdioServer, McpConfigError, StdioEnv,
};
use crate::chat::backend::{ChatBackend, ChatLaunch, ChatSession, TurnIo};
use crate::config::FxChat;
use crate::subprocess::SubprocessError;
use agent_client_protocol::schema::v1::McpServerStdio;
use ralph_core::chat::{OpeningMemory, MCPTOOLS_SERVER};
use ralph_core::chat_backend::{Caps, FX_CHAT};
use ralph_core::chat_memory::ViewSplit;
use ralph_core::chat_skills::{append_fx_skills, ChatSkill};
use ralph_core::chat_tools::{chat_tool_policy, ToolPolicy};
use ralph_core::claude_md::append_claude_md;
use ralph_core::worker::PermissionMode;
use std::io;
use std::path::PathBuf;

#[derive(Clone)]
pub struct FxChatMcp(Vec<McpServerStdio>);

impl FxChatMcp {
    pub fn from_claude_config(bytes: &[u8]) -> Result<Self, McpConfigError> {
        let entries = parse_claude_mcp(bytes, StdioEnv::Empty, |name| !name.is_mcptools())?;
        Ok(Self(
            entries
                .into_iter()
                .filter_map(ClaudeMcpServer::into_stdio)
                .map(ClaudeStdioServer::into_acp)
                .collect(),
        ))
    }

    pub(crate) fn servers(&self) -> &[McpServerStdio] {
        &self.0
    }

    pub(crate) fn policy(&self) -> ToolPolicy {
        chat_tool_policy(
            self.0
                .iter()
                .map(|server| server.name.as_str())
                .chain([MCPTOOLS_SERVER]),
        )
    }
}

pub struct FxSlot {
    pub cwd: PathBuf,
    pub selection: FxChat,
    pub permissions: PermissionMode,
    pub mcp: FxChatMcp,
    pub claude_md: String,
    pub skills: Vec<ChatSkill>,
}

impl ChatBackend for FxSlot {
    fn capabilities(&self) -> Caps {
        FX_CHAT
    }

    fn opening_memory<'a>(&self, view: &'a ViewSplit) -> OpeningMemory<'a> {
        OpeningMemory::FirstTurn(view)
    }

    fn spawn(
        &self,
        launch: &ChatLaunch,
        io: &TurnIo,
    ) -> Result<Box<dyn ChatSession>, SubprocessError> {
        let system = SystemPrompt::try_from(append_fx_skills(
            &append_claude_md(launch.system, &self.claude_md),
            &self.skills,
        ))
        .map_err(|message| SubprocessError::SpawnFailed(io::Error::other(message)))?;
        let live = AcpLive::open(LiveLaunch::Fx {
            cwd: &self.cwd,
            selection: &self.selection,
            system,
            mcp: self.mcp.clone(),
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
    use ralph_core::chat_tools::{tool_verdict, ToolVerdict};
    use ralph_core::turn_event::{TurnEvent, TurnSink};
    use ralph_core::worker::claude_tool_name;
    use std::path::Path;
    use std::sync::Arc;

    #[test]
    fn profile_mcptools_is_skipped_and_other_stdio_env_is_empty() {
        for mcptools in [
            None,
            Some(serde_json::json!({"command":"mcptools","args":["mcp","stdio","--code-mode"]})),
            Some(serde_json::json!({"command":"x","args":[42]})),
            Some(serde_json::json!(null)),
        ] {
            let mut config = serde_json::json!({"mcpServers": {
                "ralph-chat": {"command":"ralph", "args":["chat-mcp"], "env":{"SECRET":"value"}},
                "other": {"command":"npx", "args":["connector", "--stdio"], "env":{"TOKEN":"secret"}},
                "remote": {"type":"http"}
            }});
            if let Some(mcptools) = mcptools {
                config["mcpServers"]["mcptools"] = mcptools;
            }
            let mcp = FxChatMcp::from_claude_config(&serde_json::to_vec(&config).unwrap()).unwrap();
            let servers = mcp.servers();
            assert_eq!(servers.len(), 2);
            let other = servers
                .iter()
                .find(|server| server.name == "other")
                .unwrap();
            assert_eq!(other.command, Path::new("npx"));
            assert_eq!(other.args, ["connector", "--stdio"]);
            let chat = servers
                .iter()
                .find(|server| server.name == "ralph-chat")
                .unwrap();
            assert_eq!(chat.command, Path::new("ralph"));
            assert_eq!(chat.args, ["chat-mcp"]);
            assert!(servers.iter().all(|server| server.env.is_empty()));
            let policy = mcp.policy();
            for (name, expected) in [
                ("mcp_mcptools_find_tools", ToolVerdict::Allow),
                ("mcp_mcptools_call_tool", ToolVerdict::Ask),
                ("mcp_mcptools_execute", ToolVerdict::Ask),
                ("mcp_ralph-chat_report", ToolVerdict::Allow),
                ("mcp_other_search", ToolVerdict::Allow),
                ("mcp_remote_search", ToolVerdict::Ask),
            ] {
                assert_eq!(tool_verdict(&policy, &claude_tool_name(name)), expected);
            }
        }
        assert!(FxChatMcp::from_claude_config(
            br#"{"mcpServers":{"other":{"command":"x","args":[null]}}}"#
        )
        .is_err());
        assert!(FxChatMcp::from_claude_config(b"{").is_err());
    }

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
            mcp: FxChatMcp::from_claude_config(b"{}").unwrap(),
            claude_md: String::new(),
            skills: Vec::new(),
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

    #[test]
    fn fx_slot_rejects_oversized_skills_system_prompt_before_spawning() {
        let slot = FxSlot {
            cwd: PathBuf::from("/tmp"),
            selection: FxChat::default(),
            permissions: PermissionMode::Ask,
            mcp: FxChatMcp::from_claude_config(b"{}").unwrap(),
            claude_md: String::new(),
            skills: vec![ChatSkill {
                name: "huge".to_string(),
                dir: PathBuf::from("/skills/huge"),
                skill_md: format!("---\ndescription: {}\n---\nBody\n", "x".repeat(65_536)),
            }],
        };
        let io = TurnIo {
            sink: Arc::new(Quiet),
            gate: None,
            show_tools: false,
            terminated: || false,
        };
        let launch = ChatLaunch {
            store_dir: Path::new("/tmp"),
            system: "rules",
        };
        let err = match slot.spawn(&launch, &io) {
            Ok(_) => panic!("expected oversized system prompt to fail"),
            Err(err) => err.to_string(),
        };
        assert!(err.contains("65,536 bytes"), "{err}");
    }
}
