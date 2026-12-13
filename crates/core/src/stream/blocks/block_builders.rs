use super::find_tools::call_key;
use super::memory_view::MemoryCall;
use super::output_block::{
    GrepInvocationBuilder, OutputBlock, TodoItem, ToolInvocationVariant, ToolResultVariant,
};
use super::subagent::classify_subagent;
use super::types::{GrepParams, VerboseToolsConfig, WriteSnapshot};
use super::utils::extract_key_argument_for_tool;
use super::{CallToolInvocation, CallToolPermissions, CatalogToolName};
use crate::stream::{BuiltinTool, ToolInvocation, ToolName};

pub fn input_str<'a>(invocation: Option<&'a ToolInvocation>, key: &str) -> Option<&'a str> {
    invocation?.input.get(key)?.as_str()
}

pub(super) struct AgyCommand<'a> {
    command: &'a str,
    description: Option<&'a str>,
}

impl<'a> AgyCommand<'a> {
    pub(super) fn from_invocation(invocation: &'a ToolInvocation) -> Option<Self> {
        if !matches!(&invocation.name, ToolName::Other(name) if name == "run_command") {
            return None;
        }
        let input = Some(invocation);
        let command = input_str(input, "CommandLine")
            .filter(|value| !value.trim().is_empty())
            .or_else(|| input_str(input, "command").filter(|value| !value.trim().is_empty()))?;
        let description =
            input_str(input, "toolSummary").or_else(|| input_str(input, "description"));
        Some(Self {
            command,
            description,
        })
    }
}

pub(super) fn catalog_target(invocation: &ToolInvocation) -> Option<CatalogToolName> {
    invocation
        .name
        .is_mcp("mcptools", "call_tool")
        .then_some(())?;
    CatalogToolName::parse(input_str(Some(invocation), "name")?)
}

fn input_flag(invocation: &ToolInvocation, key: &str) -> bool {
    invocation
        .input
        .get(key)
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

pub fn build_tool_invocation_block(
    invocation: &ToolInvocation,
    verbose: &VerboseToolsConfig,
) -> OutputBlock {
    if let Some(call) = classify_subagent(invocation) {
        return OutputBlock::tool_invocation(
            invocation.name.as_wire_name(),
            ToolInvocationVariant::Subagent { call },
        );
    }
    if let Some(shell) = AgyCommand::from_invocation(invocation) {
        return OutputBlock::tool_invocation(
            invocation.name.as_wire_name(),
            ToolInvocationVariant::Bash {
                command: shell.command.to_string(),
                description: shell.description.map(String::from),
            },
        );
    }
    if let Some(call) = super::chat_call(invocation) {
        return OutputBlock::tool_invocation(
            invocation.name.as_wire_name(),
            ToolInvocationVariant::ChatTool { call },
        );
    }
    if let Some(call) = super::worker_call(invocation) {
        return OutputBlock::tool_invocation(
            invocation.name.as_wire_name(),
            ToolInvocationVariant::Worker { call },
        );
    }
    let input = Some(invocation);
    let variant = match &invocation.name {
        ToolName::Builtin(BuiltinTool::Bash) => ToolInvocationVariant::Bash {
            command: input_str(input, "command").unwrap_or("").to_string(),
            description: input_str(input, "description").map(String::from),
        },
        name if name.is_mcp("mcptools", "call_tool") => match catalog_target(invocation) {
            Some(target) => ToolInvocationVariant::CallTool(CallToolInvocation {
                target,
                permissions: CallToolPermissions {
                    allow_writes: input_flag(invocation, "allowWrites"),
                    allow_spend: input_flag(invocation, "allowSpend"),
                },
                summary: input_str(input, "toolSummary").and_then(|text| {
                    let cleaned: String = text
                        .trim()
                        .chars()
                        .map(|c| if c.is_control() { ' ' } else { c })
                        .take(100)
                        .collect();
                    let trimmed = cleaned.trim();
                    (!trimmed.is_empty()).then(|| trimmed.to_owned())
                }),
            }),
            None => ToolInvocationVariant::Default {
                key_argument: None,
                is_path: false,
            },
        },
        name if name.is_mcp("mcptools", "execute") => ToolInvocationVariant::Script {
            code: input_str(input, "code").unwrap_or("").to_string(),
            allow_writes: input_flag(invocation, "allowWrites"),
            allow_spend: input_flag(invocation, "allowSpend"),
            timeout_secs: invocation.input.get("timeoutSecs").and_then(|v| v.as_u64()),
        },
        ToolName::Builtin(
            tool @ (BuiltinTool::Grep
            | BuiltinTool::Read
            | BuiltinTool::Glob
            | BuiltinTool::TodoWrite),
        ) if !verbose.is_verbose(tool.as_str()) => default_invocation(invocation),
        ToolName::Builtin(BuiltinTool::Grep) => {
            grep_invocation(&GrepParams::from_invocation_input(&invocation.input))
        }
        ToolName::Builtin(BuiltinTool::Read) => ToolInvocationVariant::Read {
            file_path: input_str(input, "file_path")
                .unwrap_or("(unknown file)")
                .to_string(),
            offset: invocation.input.get("offset").and_then(|v| v.as_u64()),
            limit: invocation.input.get("limit").and_then(|v| v.as_u64()),
        },
        ToolName::Builtin(BuiltinTool::Glob) => ToolInvocationVariant::Glob {
            pattern: input_str(input, "pattern").unwrap_or("*").to_string(),
            path: input_str(input, "path").map(String::from),
        },
        ToolName::Builtin(BuiltinTool::TodoWrite) => ToolInvocationVariant::TodoWrite {
            todos: invocation
                .input
                .get("todos")
                .and_then(|v| v.as_array())
                .map(|items| items.iter().map(todo_item).collect())
                .unwrap_or_default(),
        },
        _ => default_invocation(invocation),
    };
    OutputBlock::tool_invocation(invocation.name.as_wire_name(), variant)
}

fn default_invocation(invocation: &ToolInvocation) -> ToolInvocationVariant {
    if invocation.name.is_mcp("mcptools", "find_tools") {
        return ToolInvocationVariant::Default {
            key_argument: call_key(&invocation.input),
            is_path: false,
        };
    }
    if let Some(call) = MemoryCall::from_invocation(invocation) {
        return ToolInvocationVariant::Default {
            key_argument: Some(call.query).filter(|query| !query.is_empty()),
            is_path: false,
        };
    }
    let key_arg = extract_key_argument_for_tool(&invocation.name, &invocation.input);
    ToolInvocationVariant::Default {
        is_path: key_arg.as_ref().is_some_and(|a| a.is_path),
        key_argument: key_arg.map(|a| a.value),
    }
}

fn grep_invocation(params: &GrepParams) -> ToolInvocationVariant {
    let mut builder = GrepInvocationBuilder::new(&params.pattern);
    if let Some(path) = &params.path {
        builder = builder.path(path);
    }
    if let Some(mode) = &params.output_mode {
        builder = builder.output_mode(mode);
    }
    if let Some(glob) = &params.glob {
        builder = builder.glob(glob);
    }
    if let Some(ft) = &params.file_type {
        builder = builder.file_type(ft);
    }
    if params.case_insensitive {
        builder = builder.case_insensitive(true);
    }
    builder.build()
}

fn todo_item(item: &serde_json::Value) -> TodoItem {
    let field = |key: &str| item.get(key).and_then(|v| v.as_str()).map(String::from);
    TodoItem {
        content: field("content").unwrap_or_default(),
        status: field("status").unwrap_or_default(),
        active_form: field("activeForm"),
    }
}

pub fn write_result_variant(snapshot: WriteSnapshot, after: Option<String>) -> ToolResultVariant {
    let file_path = snapshot.file_path;
    let before = snapshot.content.unwrap_or_default();
    match after {
        Some(content) if !snapshot.file_existed && !content.is_empty() => {
            ToolResultVariant::WriteNewFile { file_path, content }
        }
        Some(after) if snapshot.file_existed && after != before => {
            ToolResultVariant::WriteOverwrite {
                file_path,
                before_content: before,
                after_content: after,
            }
        }
        _ => ToolResultVariant::WriteNoChanges {
            file_path,
            is_new_file: !snapshot.file_existed,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_helpers::{create_test_invocation, expect_tool_invocation};
    use super::*;
    use serde_json::json;

    #[test]
    fn test_build_bash_invocation_block() {
        let invocation = create_test_invocation(
            "Bash",
            json!({
                "command": "ls -la",
                "description": "List files"
            }),
        );

        let block = build_tool_invocation_block(&invocation, &VerboseToolsConfig::all());
        let inv = expect_tool_invocation(block);

        assert_eq!(inv.tool_name, "Bash");
        match inv.variant {
            ToolInvocationVariant::Bash {
                command,
                description,
            } => {
                assert_eq!(command, "ls -la");
                assert_eq!(description, Some("List files".to_string()));
            }
            _ => panic!("Expected Bash variant"),
        }
    }

    #[test]
    fn test_build_grep_invocation_block() {
        let invocation = create_test_invocation(
            "Grep",
            json!({
                "pattern": "fn main",
                "path": "src/",
                "output_mode": "content",
                "-i": true
            }),
        );

        let block = build_tool_invocation_block(&invocation, &VerboseToolsConfig::all());
        let inv = expect_tool_invocation(block);

        assert_eq!(inv.tool_name, "Grep");
        match inv.variant {
            ToolInvocationVariant::Grep {
                pattern,
                path,
                output_mode,
                case_insensitive,
                ..
            } => {
                assert_eq!(pattern, "fn main");
                assert_eq!(path, Some("src/".to_string()));
                assert_eq!(output_mode, Some("content".to_string()));
                assert!(case_insensitive);
            }
            _ => panic!("Expected Grep variant"),
        }
    }

    #[test]
    fn test_build_default_invocation_block() {
        let invocation = create_test_invocation(
            "WebFetch",
            json!({
                "url": "https://example.com"
            }),
        );

        let block = build_tool_invocation_block(&invocation, &VerboseToolsConfig::all());
        let inv = expect_tool_invocation(block);

        assert_eq!(inv.tool_name, "WebFetch");
        match inv.variant {
            ToolInvocationVariant::Default { key_argument, .. } => {
                assert_eq!(key_argument, Some("https://example.com".to_string()));
            }
            _ => panic!("Expected Default variant"),
        }
    }

    #[test]
    fn test_build_todowrite_invocation_block() {
        let invocation = create_test_invocation(
            "TodoWrite",
            json!({
                "todos": [
                    {"content": "Fix bug", "status": "in_progress", "activeForm": "Fixing bug"},
                    {"content": "Write tests", "status": "pending"}
                ]
            }),
        );

        let block = build_tool_invocation_block(&invocation, &VerboseToolsConfig::all());
        let inv = expect_tool_invocation(block);

        assert_eq!(inv.tool_name, "TodoWrite");
        match inv.variant {
            ToolInvocationVariant::TodoWrite { todos } => {
                assert_eq!(todos.len(), 2);
                assert_eq!(todos[0].content, "Fix bug");
                assert_eq!(todos[0].status, "in_progress");
                assert_eq!(todos[0].active_form, Some("Fixing bug".to_string()));
                assert_eq!(todos[1].content, "Write tests");
                assert_eq!(todos[1].status, "pending");
                assert_eq!(todos[1].active_form, None);
            }
            _ => panic!("Expected TodoWrite variant"),
        }
    }

    #[test]
    fn test_build_read_invocation_block() {
        let invocation = create_test_invocation(
            "Read",
            json!({"file_path": "src/main.rs", "offset": 10, "limit": 20}),
        );

        let inv = expect_tool_invocation(build_tool_invocation_block(
            &invocation,
            &VerboseToolsConfig::all(),
        ));

        assert_eq!(
            inv.variant,
            ToolInvocationVariant::Read {
                file_path: "src/main.rs".to_string(),
                offset: Some(10),
                limit: Some(20),
            }
        );
    }

    #[test]
    fn test_build_glob_invocation_block() {
        let invocation =
            create_test_invocation("Glob", json!({"pattern": "**/*.rs", "path": "crates"}));

        let inv = expect_tool_invocation(build_tool_invocation_block(
            &invocation,
            &VerboseToolsConfig::all(),
        ));

        assert_eq!(
            inv.variant,
            ToolInvocationVariant::Glob {
                pattern: "**/*.rs".to_string(),
                path: Some("crates".to_string()),
            }
        );
    }

    fn write_snapshot(content: Option<&str>, file_existed: bool) -> WriteSnapshot {
        WriteSnapshot {
            file_path: "a.txt".to_string(),
            content: content.map(String::from),
            file_existed,
        }
    }

    #[test]
    fn test_write_block_for_new_file() {
        assert_eq!(
            write_result_variant(write_snapshot(None, false), Some("hi".to_string())),
            ToolResultVariant::WriteNewFile {
                file_path: "a.txt".to_string(),
                content: "hi".to_string(),
            },
        );
    }

    #[test]
    fn test_write_block_with_same_content_has_no_changes() {
        assert_eq!(
            write_result_variant(write_snapshot(Some("hi"), true), Some("hi".to_string())),
            ToolResultVariant::WriteNoChanges {
                file_path: "a.txt".to_string(),
                is_new_file: false,
            },
        );
    }

    #[test]
    fn test_write_block_for_overwrite() {
        assert_eq!(
            write_result_variant(write_snapshot(Some("old"), true), Some("new".to_string())),
            ToolResultVariant::WriteOverwrite {
                file_path: "a.txt".to_string(),
                before_content: "old".to_string(),
                after_content: "new".to_string(),
            },
        );
    }

    #[test]
    fn test_build_script_invocation_block() {
        let invocation = create_test_invocation(
            "mcp__mcptools__execute",
            json!({"code": "return 1;", "allowWrites": true, "timeoutSecs": 30}),
        );

        let inv = expect_tool_invocation(build_tool_invocation_block(
            &invocation,
            &VerboseToolsConfig::all(),
        ));

        assert_eq!(
            inv.variant,
            ToolInvocationVariant::Script {
                code: "return 1;".to_string(),
                allow_writes: true,
                allow_spend: false,
                timeout_secs: Some(30),
            }
        );
    }

    #[test]
    fn script_invocation_without_code_has_empty_code() {
        let invocation = create_test_invocation("mcp__mcptools__execute", json!({}));

        let inv = expect_tool_invocation(build_tool_invocation_block(
            &invocation,
            &VerboseToolsConfig::all(),
        ));

        assert_eq!(
            inv.variant,
            ToolInvocationVariant::Script {
                code: String::new(),
                allow_writes: false,
                allow_spend: false,
                timeout_secs: None,
            }
        );
    }

    #[test]
    fn other_mcptools_tools_stay_default() {
        let invocation = create_test_invocation("mcp__mcptools__call_tool", json!({"code": "x"}));

        let inv = expect_tool_invocation(build_tool_invocation_block(
            &invocation,
            &VerboseToolsConfig::all(),
        ));

        assert!(matches!(inv.variant, ToolInvocationVariant::Default { .. }));
    }

    #[test]
    fn find_tools_invocation_shows_the_call_key() {
        let invocation = create_test_invocation(
            "mcp__mcptools__find_tools",
            json!({"task": "get linear issue", "k": 3}),
        );
        let block = build_tool_invocation_block(&invocation, &VerboseToolsConfig::default());
        assert_eq!(
            expect_tool_invocation(block).variant,
            ToolInvocationVariant::Default {
                key_argument: Some("get linear issue  k:3".to_string()),
                is_path: false,
            }
        );
    }
}
