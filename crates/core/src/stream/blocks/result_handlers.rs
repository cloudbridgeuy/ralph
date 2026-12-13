use std::borrow::Cow;
use std::path::Path;

use crate::chunk::is_unfenced_diff;
use crate::stream::{BuiltinTool, ToolInvocation, ToolName, ToolResult};

use super::block_builders::{catalog_target, input_str, write_result_variant, AgyCommand};
use super::diff::{edit_diff, notebook_diff};
use super::find_tools::found_tools;
use super::utils::{count_non_empty_lines, is_content_truncated};
use super::{
    CallToolResult, EditSnapshot, Files, NotebookSnapshot, OutputBlock, ToolResultVariant,
    VerboseToolsConfig, WriteSnapshot,
};

pub enum Snapshot {
    Edit(EditSnapshot),
    Write(WriteSnapshot),
    Notebook(NotebookSnapshot),
}

pub fn build_result_block(
    verbose: &VerboseToolsConfig,
    result: &ToolResult,
    invocation: Option<&ToolInvocation>,
    snapshot: Option<Snapshot>,
    files: &dyn Files,
) -> OutputBlock {
    let tool_name = invocation.map(|inv| &inv.name);
    let display_name = invocation.map_or(Cow::Borrowed("Unknown"), |inv| inv.name.as_wire_name());
    let content = result.output().map(str::to_string);
    let is_error = result.is_error();
    let variant = match snapshot {
        _ if tool_name == Some(&ToolName::Builtin(BuiltinTool::Edit))
            && !is_error
            && content.as_deref().is_some_and(is_unfenced_diff) =>
        {
            ToolResultVariant::EditDiff {
                file_path: input_str(invocation, "file_path")
                    .unwrap_or("unknown file")
                    .to_string(),
                diff_content: content.unwrap_or_default(),
            }
        }
        Some(snapshot) if !is_error => snapshot_variant(snapshot, files),
        _ => plain_variant(verbose, tool_name, result, invocation),
    };
    OutputBlock::tool_result(display_name, is_error, variant)
}

fn snapshot_variant(snapshot: Snapshot, files: &dyn Files) -> ToolResultVariant {
    match snapshot {
        Snapshot::Edit(snap) if snap.old_string.is_some() || snap.new_string.is_some() => {
            ToolResultVariant::EditBeforeAfter {
                old_content: snap.old_string.unwrap_or_default(),
                new_content: snap.new_string.unwrap_or_default(),
                file_path: snap.file_path,
            }
        }
        Snapshot::Edit(snap) => match files
            .read_text(Path::new(&snap.file_path))
            .and_then(|after| edit_diff(&snap, &after))
        {
            Some(diff_content) => ToolResultVariant::EditDiff {
                file_path: snap.file_path,
                diff_content,
            },
            None => ToolResultVariant::EditNoChanges {
                file_path: snap.file_path,
            },
        },
        Snapshot::Write(snap) => {
            let after = files.read_text(Path::new(&snap.file_path));
            write_result_variant(snap, after)
        }
        Snapshot::Notebook(snap) => {
            let notebook_json = (snap.edit_mode != "delete")
                .then(|| files.read_text(Path::new(&snap.notebook_path)))
                .flatten();
            ToolResultVariant::NotebookEdit {
                diff_content: notebook_diff(&snap, notebook_json.as_deref()),
                notebook_path: snap.notebook_path,
                cell_identifier: snap.cell_identifier,
                cell_type: snap.cell_type,
                edit_mode: snap.edit_mode,
            }
        }
    }
}

fn plain_variant(
    verbose: &VerboseToolsConfig,
    tool_name: Option<&ToolName>,
    result: &ToolResult,
    invocation: Option<&ToolInvocation>,
) -> ToolResultVariant {
    if let Some(reply) = invocation.and_then(|inv| super::worker_reply(inv, result)) {
        return ToolResultVariant::Worker { reply };
    }
    let content = result.output().map(str::to_string);
    let is_error = result.is_error();
    if let Some(op) = tool_name.and_then(super::chat_op) {
        return ToolResultVariant::ChatTool {
            reply: super::ChatReply::Detail { op, content },
        };
    }
    let text = content.as_deref().unwrap_or("");
    let verbose_tool = matches!(
        tool_name,
        Some(ToolName::Builtin(
            tool @ (BuiltinTool::Read
            | BuiltinTool::Grep
            | BuiltinTool::Glob
            | BuiltinTool::TodoWrite)
        )) if verbose.is_verbose(tool.as_str())
    );
    match tool_name {
        Some(ToolName::Builtin(BuiltinTool::Bash)) => ToolResultVariant::Bash {
            truncated: is_content_truncated(text),
            content,
        },
        _ if invocation.and_then(AgyCommand::from_invocation).is_some() => {
            ToolResultVariant::Bash {
                truncated: is_content_truncated(text),
                content,
            }
        }
        Some(ToolName::Builtin(BuiltinTool::Read | BuiltinTool::Grep | BuiltinTool::Glob))
            if verbose_tool && is_error =>
        {
            ToolResultVariant::ToolError { content }
        }
        Some(ToolName::Builtin(BuiltinTool::Read)) if verbose_tool => ToolResultVariant::Read {
            file_path: input_str(invocation, "file_path").unwrap_or("").to_string(),
            line_count: text.lines().count(),
            truncated: is_content_truncated(text),
            content: text.to_string(),
        },
        Some(ToolName::Builtin(BuiltinTool::Grep)) if verbose_tool => ToolResultVariant::Grep {
            match_count: count_non_empty_lines(text),
            output_mode: input_str(invocation, "output_mode")
                .unwrap_or("files_with_matches")
                .to_string(),
            content: text.to_string(),
        },
        Some(ToolName::Builtin(BuiltinTool::Glob)) if verbose_tool => ToolResultVariant::Glob {
            file_count: count_non_empty_lines(text),
            truncated: is_content_truncated(text),
            content: text.to_string(),
        },
        Some(ToolName::Builtin(BuiltinTool::TodoWrite)) if verbose_tool => {
            ToolResultVariant::TodoWrite { message: content }
        }
        Some(name) if name.is_mcp("mcptools", "call_tool") => {
            match invocation.and_then(catalog_target) {
                Some(target) => ToolResultVariant::CallTool(CallToolResult {
                    target,
                    truncated: is_content_truncated(text),
                    content,
                }),
                None => ToolResultVariant::Default { content },
            }
        }
        Some(name) if name.is_mcp("mcptools", "execute") => {
            script_result(text).unwrap_or(ToolResultVariant::Default { content })
        }
        Some(name) if name.is_mcp("mcptools", "find_tools") && !is_error => found_tools(text)
            .map_or(
                ToolResultVariant::Default { content },
                ToolResultVariant::FindTools,
            ),
        _ => ToolResultVariant::Default { content },
    }
}

fn script_result(text: &str) -> Option<ToolResultVariant> {
    let serde_json::Value::Object(fields) = serde_json::from_str(text).ok()? else {
        return None;
    };
    let shown = |value: &serde_json::Value| match value {
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let optional = |key: &str| fields.get(key).filter(|v| !v.is_null()).map(shown);
    let logs = match fields.get("logs") {
        Some(serde_json::Value::Array(items)) => items.iter().map(shown).collect(),
        Some(serde_json::Value::Null) | None => Vec::new(),
        Some(other) => vec![shown(other)],
    };
    let variant = ToolResultVariant::Script {
        logs,
        result: optional("result"),
        error: optional("error"),
        trace_id: optional("traceId"),
    };
    let has_fields = ["logs", "result", "error", "traceId"]
        .iter()
        .any(|key| fields.contains_key(*key));
    has_fields.then_some(variant)
}

#[cfg(test)]
mod tests {
    use super::super::find_tools::FindToolsFound;
    use super::super::test_helpers::create_test_invocation;
    use super::super::ImageFile;
    use super::*;
    use crate::stream::{ToolCallId, ToolOutcome, ToolOutput, ToolResult};
    use serde_json::json;

    struct NoFiles;

    impl Files for NoFiles {
        fn read_text(&self, _path: &Path) -> Option<String> {
            None
        }

        fn exists(&self, _path: &Path) -> bool {
            false
        }

        fn image(&self, path: &str) -> ImageFile {
            ImageFile {
                path: path.to_string(),
                shown: path.into(),
                bytes: None,
            }
        }
    }

    fn execute_result(content: &str, is_error: bool) -> ToolResultVariant {
        tool_result("mcp__mcptools__execute", content, is_error)
    }

    fn find_tools_result(content: &str, is_error: bool) -> ToolResultVariant {
        tool_result("mcp__mcptools__find_tools", content, is_error)
    }

    fn tool_result(name: &str, content: &str, is_error: bool) -> ToolResultVariant {
        let invocation = create_test_invocation(name, json!({}));
        let outcome = if is_error {
            ToolOutcome::Error
        } else {
            ToolOutcome::Ok
        };
        let result = ToolResult::visible(
            ToolCallId::parse("test-id"),
            outcome,
            ToolOutput::new(content),
        );
        match build_result_block(
            &VerboseToolsConfig::default(),
            &result,
            Some(&invocation),
            None,
            &NoFiles,
        ) {
            OutputBlock::ToolResult(block) => block.variant,
            _ => panic!("Expected ToolResult"),
        }
    }

    #[test]
    fn execute_result_splits_the_json_fields() {
        let content = json!({
            "logs": ["a", "b"],
            "result": {"n": 1},
            "error": null,
            "traceId": "t-1"
        })
        .to_string();
        assert_eq!(
            execute_result(&content, false),
            ToolResultVariant::Script {
                logs: vec!["a".to_string(), "b".to_string()],
                result: Some("{\"n\":1}".to_string()),
                error: None,
                trace_id: Some("t-1".to_string()),
            }
        );
    }

    #[test]
    fn execute_result_keeps_string_values_unquoted() {
        let content = json!({"logs": [1, "x"], "result": "done", "error": "boom"}).to_string();
        assert_eq!(
            execute_result(&content, true),
            ToolResultVariant::Script {
                logs: vec!["1".to_string(), "x".to_string()],
                result: Some("done".to_string()),
                error: Some("boom".to_string()),
                trace_id: None,
            }
        );
    }

    #[test]
    fn execute_result_that_is_not_the_json_object_stays_default() {
        for content in ["plain text", "[1,2]", "{}", "{\"other\":1}"] {
            assert_eq!(
                execute_result(content, false),
                ToolResultVariant::Default {
                    content: Some(content.to_string())
                }
            );
        }
    }

    #[test]
    fn find_tools_result_becomes_the_compact_variant() {
        let content = json!({
            "kind": "domains",
            "domains": ["linear", "slack"]
        })
        .to_string();
        assert_eq!(
            find_tools_result(&content, false),
            ToolResultVariant::FindTools(FindToolsFound::Domains(vec![
                "linear".to_string(),
                "slack".to_string()
            ]))
        );
    }

    #[test]
    fn plain_text_error_stays_a_default_result() {
        let content = "set exactly one of task, domain, listDomains";
        assert_eq!(
            find_tools_result(content, false),
            ToolResultVariant::Default {
                content: Some(content.to_string())
            }
        );
    }

    #[test]
    fn error_flagged_result_stays_default_even_when_the_json_is_valid() {
        let content = json!({"kind": "domains", "domains": ["linear"]}).to_string();
        assert_eq!(
            find_tools_result(&content, true),
            ToolResultVariant::Default {
                content: Some(content)
            }
        );
    }
}
