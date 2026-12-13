use ralph_core::chat_spec::Keyword;
use ralph_core::stream::blocks::{ChatCall, ChatOp, ChatReply};
use ralph_core::workers_view::cut;
use unicode_width::UnicodeWidthStr;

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

pub(crate) fn render_chat_call(ctx: &RenderContext, call: &ChatCall) -> String {
    match call {
        ChatCall::Workers { .. } if ctx.width < 72 => render_operation_call(ctx, "Workers", None),
        ChatCall::Workers { purpose } => render_operation_call(
            ctx,
            "Workers",
            purpose
                .as_ref()
                .map(|value| format!("· {value}"))
                .as_deref(),
        ),
        ChatCall::StageAdd {
            kind,
            reference,
            text,
        } => {
            let name = format!("Stage {}", kind.word());
            let headline = match reference {
                Some(reference) => format!("▶ {name} · {reference} · {text}"),
                None => format!("▶ {name} · {text}"),
            };
            if ctx.width < 72 || headline.width() > ctx.width {
                let reference = reference.as_ref().map(|value| format!("· {value}"));
                let mut out = render_operation_call(ctx, &name, reference.as_deref());
                out.push_str(&cut(&format!("  {text}"), ctx.width));
                out.push('\n');
                return out;
            }
            let argument = match reference {
                Some(reference) => format!("· {reference} · {text}"),
                None => format!("· {text}"),
            };
            render_operation_call(ctx, &name, Some(&argument))
        }
        ChatCall::InvalidStageAdd => render_operation_call(ctx, "Stage add (invalid input)", None),
    }
}

pub(crate) fn render_chat_reply(ctx: &RenderContext, reply: &ChatReply, is_error: bool) -> String {
    match reply {
        ChatReply::Added { number } => {
            if is_error {
                render_operation_result(ctx, "Stage add", true)
            } else {
                render_operation_result(ctx, &format!("Stage {number} added"), false)
            }
        }
        ChatReply::Workers { roster } => {
            if is_error {
                return render_operation_result(ctx, "Workers", true);
            }
            let count = roster.rows().len() + roster.omitted();
            if count == 0 {
                return render_operation_result(ctx, "No workers", false);
            }
            let noun = if count == 1 { "worker" } else { "workers" };
            let mut out = render_operation_result(ctx, &format!("{count} {noun}"), false);
            for row in roster.rows() {
                let state = row.state.map_or("-", |state| state.as_str());
                if ctx.width < 72 || 2 + row.id.as_str().width() + 3 + state.width() > ctx.width {
                    let suffix = format!(" · {state}");
                    let room = ctx.width.saturating_sub(2 + suffix.width());
                    let id = cut(row.id.as_str(), room);
                    out.push_str(&cut(&format!("  {id}{suffix}"), ctx.width));
                    out.push('\n');
                    if let Some(requests) = &row.requests {
                        out.push_str(&cut(&format!("  requests={requests}"), ctx.width));
                        out.push('\n');
                    }
                    out.push_str(&cut(
                        &format!("  {} · {}", row.harness.as_str(), row.report),
                        ctx.width,
                    ));
                    out.push('\n');
                    continue;
                }
                let requests = row
                    .requests
                    .as_ref()
                    .map(|r| format!(" · requests={r}"))
                    .unwrap_or_default();
                out.push_str(&cut(
                    &format!(
                        "  {} · {state} · {}{requests} · {}",
                        row.id,
                        row.harness.as_str(),
                        row.report
                    ),
                    ctx.width,
                ));
                out.push('\n');
            }
            if roster.omitted() > 0 {
                out.push_str(&cut(&format!("  … {} more", roster.omitted()), ctx.width));
                out.push('\n');
            }
            out
        }
        ChatReply::Detail { op, content } => {
            let name = match op {
                ChatOp::Workers => "Workers",
                ChatOp::StageAdd => "Stage add",
            };
            let mut out = render_operation_result(ctx, name, is_error);
            if let Some(content) = content {
                let mut lines = content.lines();
                let first = lines.next();
                let second = lines.next();
                let more = lines.next().is_some();
                for (line, omitted) in [(first, false), (second, more)] {
                    let Some(line) = line else { continue };
                    let clean: String = line
                        .chars()
                        .map(|c| if c.is_control() { ' ' } else { c })
                        .collect();
                    let shown = format!("  {clean}{}", if omitted { "…" } else { "" });
                    out.push_str(&cut(&shown, ctx.width));
                    out.push('\n');
                }
            }
            out
        }
    }
}
