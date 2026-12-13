use ralph_core::stream::blocks::{ChatOp, ChatReply};
use ralph_core::workers_view::cut;

use super::context::{ansi, RenderContext};

pub(crate) fn render_operation_call(
    ctx: &RenderContext,
    name: &str,
    argument: Option<&str>,
) -> String {
    let argument = argument.map(|value| {
        value
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect::<String>()
    });
    let suffix = argument
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(|value| format!(" {value}"))
        .unwrap_or_default();
    let marker = if ctx.terminal { "▶" } else { ">" };
    let header = cut(&format!("{marker} {name}{suffix}"), ctx.width);
    if ctx.terminal {
        format!("{}{}{}\n", ctx.tools.name_fg(), header, ansi::RESET)
    } else {
        format!("{header}\n")
    }
}

pub(crate) fn render_operation_result(ctx: &RenderContext, name: &str, is_error: bool) -> String {
    let mark = if is_error { "ERR" } else { "OK" };
    let header = cut(&format!("{mark} {name}"), ctx.width);
    if ctx.terminal {
        let color = if is_error {
            ctx.tools.error_fg()
        } else {
            ctx.tools.ok_fg()
        };
        format!("{color}{header}{}\n", ansi::RESET)
    } else {
        format!("{header}\n")
    }
}

pub(crate) fn render_chat_reply(ctx: &RenderContext, reply: &ChatReply, is_error: bool) -> String {
    let ChatReply::Detail { op, content } = reply;
    let name = match op {
        ChatOp::Workers => "Workers",
        ChatOp::StageAdd => "Stage add",
    };
    let mut out = render_operation_result(ctx, name, is_error);
    if let Some(content) = content {
        let mut lines = content.lines();
        for _ in 0..2 {
            let Some(line) = lines.next() else { break };
            let clean: String = line
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            out.push_str(&cut(&format!("  {clean}"), ctx.width));
            out.push('\n');
        }
    }
    out
}
