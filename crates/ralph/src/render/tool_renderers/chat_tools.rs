use ralph_core::stream::blocks::{ChatOp, ChatReply};
use ralph_core::workers_view::cut;

use super::context::{ansi, RenderContext};

pub(crate) fn render_chat_reply(ctx: &RenderContext, reply: &ChatReply, is_error: bool) -> String {
    let ChatReply::Detail { op, content } = reply;
    let name = match op {
        ChatOp::Workers => "Workers",
        ChatOp::StageAdd => "Stage add",
    };
    let mark = if is_error { "ERR" } else { "OK" };
    let header = cut(&format!("{mark} {name}"), ctx.width);
    let mut out = if ctx.terminal {
        let color = if is_error {
            ctx.tools.error_fg()
        } else {
            ctx.tools.ok_fg()
        };
        format!("{color}{header}{}\n", ansi::RESET)
    } else {
        format!("{header}\n")
    };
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
