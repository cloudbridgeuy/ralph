use ralph_core::stream::blocks::{CallToolInvocation, CallToolResult};

use super::context::{ansi, RenderContext};

fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

pub(crate) fn render_call_tool(ctx: &RenderContext, call: &CallToolInvocation) -> String {
    let flags = format!(
        "{}{}",
        if call.permissions.allow_writes {
            " [writes]"
        } else {
            ""
        },
        if call.permissions.allow_spend {
            " [spend]"
        } else {
            ""
        }
    );
    let header = format!("Call {}{flags}", call.target);
    let mut out = if ctx.terminal {
        format!("{}▶ {header}{}\n", ctx.tools.name_fg(), ansi::RESET)
    } else {
        format!("> {header}\n")
    };
    if let Some(summary) = &call.summary {
        let summary = clean(summary);
        let summary: String = summary.trim().chars().take(100).collect();
        if !summary.is_empty() {
            out.push_str(&format!("  {summary}\n"));
        }
    }
    out
}

pub(crate) fn render_call_result(
    ctx: &RenderContext,
    result: &CallToolResult,
    is_error: bool,
) -> String {
    let mark = if is_error { "ERR" } else { "OK" };
    let mut out = if ctx.terminal {
        let color = if is_error {
            ctx.tools.error_fg()
        } else {
            ctx.tools.ok_fg()
        };
        format!("{color}{mark} {}{}\n", result.target, ansi::RESET)
    } else {
        format!("{mark} {}\n", result.target)
    };
    let mut lines = result.content.as_deref().unwrap_or("").lines();
    for line in lines.by_ref().take(3) {
        let mut chars = line.chars().map(|c| if c.is_control() { ' ' } else { c });
        let preview: String = chars.by_ref().take(200).collect();
        let cut = chars.next().is_some();
        out.push_str(&format!("  {preview}{}\n", if cut { "…" } else { "" }));
    }
    if result.truncated || lines.next().is_some() {
        out.push_str("  …\n");
    }
    out
}
