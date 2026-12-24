use crate::chat_process::CACHE_TTL_SECS;
use crate::worker::{HarnessId, Support};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    pub harness: &'static str,
    pub cost: Support,
    pub cache_tokens: Support,
    pub cache_ttl: Support,
    pub context_tokens: Support,
    pub cancel: Support,
    pub mcp_tools: Support,
    pub system_prompt: Support,
    pub tool_blocks: Support,
}

pub const CLAUDE: Caps = Caps {
    harness: "claude",
    cost: Support::Full,
    cache_tokens: Support::Full,
    cache_ttl: Support::Full,
    context_tokens: Support::Full,
    cancel: Support::Full,
    mcp_tools: Support::Full,
    system_prompt: Support::Full,
    tool_blocks: Support::Full,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryHarness {
    Claude,
    Codex,
    Agy,
    Cursor,
    Fx,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemorySlot {
    Ready(MemoryHarness),
    NoSlot,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextPolicy {
    pub inlines_instructions: bool,
    pub all_tools_disabled: bool,
}

pub fn harness_model(harness: MemoryHarness, model: &str) -> Option<&str> {
    let claude_name = crate::chat_thread_model::is_claude_model(model);
    (harness == MemoryHarness::Claude || !claude_name).then_some(model)
}

pub fn memory_slot(name: &str) -> MemorySlot {
    match MemoryHarness::parse(name) {
        Some(harness) => MemorySlot::Ready(harness),
        None if HarnessId::ALL.iter().any(|id| id.as_str() == name) => MemorySlot::NoSlot,
        None => MemorySlot::Unknown,
    }
}

impl MemoryHarness {
    pub const NAMES: &'static str = "claude, codex, agy, cursor or fx";

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "agy" => Some(Self::Agy),
            "cursor" => Some(Self::Cursor),
            "fx" => Some(Self::Fx),
            _ => None,
        }
    }

    pub fn caps(self) -> Caps {
        match self {
            Self::Claude => CLAUDE,
            Self::Codex => Caps {
                harness: "codex",
                cost: Support::None,
                ..CLAUDE
            },
            Self::Agy => AGY,
            Self::Cursor => Caps {
                harness: "cursor",
                cost: Support::None,
                ..CLAUDE
            },
            Self::Fx => Caps {
                harness: "fx",
                cost: Support::None,
                cache_ttl: Support::None,
                ..CLAUDE
            },
        }
    }

    pub fn ran_model(self, reported: Option<&str>, requested: Option<&str>) -> String {
        reported
            .filter(|model| !model.trim().is_empty())
            .or(requested)
            .map_or_else(
                || format!("{} default", self.caps().harness),
                str::to_string,
            )
    }

    pub fn text_policy(self) -> TextPolicy {
        TextPolicy {
            inlines_instructions: self.inlines_instructions(),
            all_tools_disabled: false,
        }
    }

    pub fn inlines_instructions(self) -> bool {
        matches!(self, Self::Codex | Self::Agy | Self::Cursor)
    }
}

pub const AGY: Caps = Caps {
    harness: "agy",
    cost: Support::None,
    cache_tokens: Support::Full,
    cache_ttl: Support::None,
    context_tokens: Support::Full,
    cancel: Support::Partial("session cancel only"),
    mcp_tools: Support::Partial("tool names use the mcp_server_tool form"),
    system_prompt: Support::Partial("first user turn"),
    tool_blocks: Support::Partial("raw output only on some tools"),
};

pub const FX_CHAT: Caps = Caps {
    harness: "fx",
    cost: Support::None,
    cache_tokens: Support::Full,
    cache_ttl: Support::None,
    context_tokens: Support::Full,
    cancel: Support::Partial("session cancel only"),
    mcp_tools: Support::Partial("stdio servers only"),
    system_prompt: Support::Full,
    tool_blocks: Support::Partial("raw output only on some tools"),
};

pub fn cache_ttl_secs(caps: &Caps) -> Option<i64> {
    match caps.cache_ttl {
        Support::None => None,
        Support::Full | Support::Partial(_) => Some(CACHE_TTL_SECS),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_policy_ignores_model() {
        for harness in [
            MemoryHarness::Claude,
            MemoryHarness::Codex,
            MemoryHarness::Agy,
            MemoryHarness::Cursor,
            MemoryHarness::Fx,
        ] {
            let policy: TextPolicy = harness.text_policy();
            assert!(!policy.all_tools_disabled, "{harness:?}");
        }
    }

    #[test]
    fn fx_chat_reports_native_prompt_counts_and_partial_tools() {
        assert_eq!(FX_CHAT.harness, "fx");
        assert_eq!(FX_CHAT.system_prompt, Support::Full);
        assert_eq!(FX_CHAT.cache_tokens, Support::Full);
        assert_eq!(FX_CHAT.context_tokens, Support::Full);
        assert_eq!(FX_CHAT.cost, Support::None);
        assert_eq!(FX_CHAT.cache_ttl, Support::None);
        assert!(matches!(FX_CHAT.cancel, Support::Partial(_)));
        assert!(matches!(FX_CHAT.mcp_tools, Support::Partial(_)));
        assert!(matches!(FX_CHAT.tool_blocks, Support::Partial(_)));
        assert_eq!(cache_ttl_secs(&FX_CHAT), None);
    }

    #[test]
    fn claude_supports_every_capability_in_full() {
        let Caps {
            harness: _,
            cost,
            cache_tokens,
            cache_ttl,
            context_tokens,
            cancel,
            mcp_tools,
            system_prompt,
            tool_blocks,
        } = CLAUDE;
        for support in [
            cost,
            cache_tokens,
            cache_ttl,
            context_tokens,
            cancel,
            mcp_tools,
            system_prompt,
            tool_blocks,
        ] {
            assert_eq!(support, Support::Full);
        }
    }

    #[test]
    fn memory_harness_parses_known_names_only() {
        assert_eq!(MemoryHarness::parse("agy"), Some(MemoryHarness::Agy));
        assert_eq!(MemoryHarness::parse("codex"), Some(MemoryHarness::Codex));
        assert_eq!(MemoryHarness::parse("claude"), Some(MemoryHarness::Claude));
        assert_eq!(MemoryHarness::parse("other"), None);
    }

    #[test]
    fn memory_harness_caps_name_the_harness_and_drop_cost() {
        assert_eq!(MemoryHarness::Claude.caps(), CLAUDE);
        for (harness, name) in [(MemoryHarness::Codex, "codex"), (MemoryHarness::Agy, "agy")] {
            let caps = harness.caps();
            assert_eq!((caps.harness, caps.cost), (name, Support::None));
        }
    }

    #[test]
    fn only_claude_keeps_instructions_out_of_the_prompt() {
        for harness in [MemoryHarness::Codex, MemoryHarness::Agy] {
            assert!(harness.inlines_instructions());
        }
        assert!(!MemoryHarness::Claude.inlines_instructions());
    }

    #[test]
    fn memory_slot_sorts_opencode_as_no_slot_and_claude_tmux_as_unknown() {
        assert_eq!(memory_slot("opencode"), MemorySlot::NoSlot);
        assert_eq!(memory_slot("claude-tmux"), MemorySlot::Unknown);
        for (name, harness) in [
            ("claude", MemoryHarness::Claude),
            ("codex", MemoryHarness::Codex),
            ("agy", MemoryHarness::Agy),
        ] {
            assert_eq!(memory_slot(name), MemorySlot::Ready(harness), "{name}");
        }
    }

    #[test]
    fn memory_slot_calls_a_typo_unknown() {
        for name in ["agyy", "", "Claude"] {
            assert_eq!(memory_slot(name), MemorySlot::Unknown, "{name:?}");
        }
    }

    #[test]
    fn the_model_that_ran_is_the_reported_one() {
        for harness in [
            MemoryHarness::Claude,
            MemoryHarness::Codex,
            MemoryHarness::Agy,
            MemoryHarness::Cursor,
        ] {
            assert_eq!(harness.ran_model(Some("ran"), Some("asked")), "ran");
            assert_eq!(harness.ran_model(Some("ran"), None), "ran");
            assert_eq!(harness.ran_model(Some(" "), Some("asked")), "asked");
        }
    }

    #[test]
    fn a_model_nobody_reported_is_the_requested_one() {
        assert_eq!(
            MemoryHarness::Codex.ran_model(None, Some("gpt-5.4")),
            "gpt-5.4"
        );
    }

    #[test]
    fn a_model_nobody_named_is_the_harness_default() {
        for (harness, name) in [
            (MemoryHarness::Codex, "codex default"),
            (MemoryHarness::Agy, "agy default"),
            (MemoryHarness::Cursor, "cursor default"),
        ] {
            assert_eq!(harness.ran_model(None, None), name);
        }
    }

    #[test]
    fn harness_model_maps_claude_names_to_the_harness_default() {
        let cursor = MemoryHarness::parse("cursor");
        for harness in [MemoryHarness::Codex, MemoryHarness::Agy]
            .into_iter()
            .chain(cursor)
        {
            for model in ["haiku", "claude-haiku-5-5", "sonnet"] {
                assert_eq!(harness_model(harness, model), None, "{harness:?} {model}");
            }
        }
    }

    #[test]
    fn an_explicit_harness_model_is_kept() {
        assert_eq!(
            harness_model(MemoryHarness::Agy, "gemini-3-flash"),
            Some("gemini-3-flash")
        );
        assert_eq!(
            harness_model(MemoryHarness::Codex, "gpt-5-codex"),
            Some("gpt-5-codex")
        );
        assert_eq!(harness_model(MemoryHarness::Claude, "haiku"), Some("haiku"));
    }

    #[test]
    fn memory_slot_makes_cursor_ready() {
        assert!(
            matches!(memory_slot("cursor"), MemorySlot::Ready(harness) if harness.caps().harness == "cursor")
        );
    }

    #[test]
    fn memory_slot_makes_fx_ready() {
        assert!(matches!(
            memory_slot("fx"),
            MemorySlot::Ready(MemoryHarness::Fx)
        ));
        assert_eq!(MemoryHarness::Fx.caps().harness, "fx");
        assert!(!MemoryHarness::Fx.inlines_instructions());
        assert_eq!(MemoryHarness::Fx.ran_model(None, None), "fx default");
        assert_eq!(harness_model(MemoryHarness::Fx, "haiku"), None);
        assert_eq!(
            harness_model(MemoryHarness::Fx, "gemini-4-hydrogen"),
            Some("gemini-4-hydrogen")
        );
        assert_eq!(
            harness_model(MemoryHarness::Fx, "anthropic/claude-haiku-4.5"),
            Some("anthropic/claude-haiku-4.5")
        );
    }
}
