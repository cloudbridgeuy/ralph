use ralph_core::stream::blocks::{truncate_string, SubagentInvocation, SubagentResult};

use super::context::{ansi, RenderContext};

const MAX_DESC_CHARS: usize = 60;
const MAX_SUMMARY_CHARS: usize = 160;

fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn paint(ctx: &RenderContext, style: &str, text: &str) -> String {
    if ctx.terminal {
        format!("{style}{text}{}", ansi::RESET)
    } else {
        text.to_string()
    }
}

fn spawn_label(agent_type: Option<&str>, role: Option<&str>) -> String {
    match (role, agent_type) {
        (Some(r), Some(t)) if r != t => format!(" {r} ({t})"),
        (Some(r), _) => format!(" {r}"),
        (None, Some(t)) => format!(" {t}"),
        (None, None) => String::new(),
    }
}

fn tools_suffix(nested_tools: usize) -> String {
    match nested_tools {
        0 => String::new(),
        1 => " (1 tool)".to_string(),
        n => format!(" ({n} tools)"),
    }
}

fn dashed(ctx: &RenderContext, text: Option<&str>) -> String {
    let Some(shown) = text
        .map(|t| truncate_string(&clean(t), MAX_DESC_CHARS))
        .filter(|t| !t.is_empty())
    else {
        return String::new();
    };
    format!(
        " {}",
        paint(ctx, &ctx.tools.args_fg(), &format!("— {shown}"))
    )
}

pub(crate) fn render_subagent_invocation(ctx: &RenderContext, call: &SubagentInvocation) -> String {
    let accent = ctx.tools.accent_fg();
    match call {
        SubagentInvocation::Spawn {
            agent_type,
            role,
            description,
            model,
            ..
        } => {
            let head = if ctx.terminal {
                paint(ctx, &accent, "◈ subagent")
            } else {
                "[subagent]".to_string()
            };
            let label = spawn_label(agent_type.as_ref().map(|n| n.as_str()), role.as_deref());
            let model_badge = model
                .as_ref()
                .map(|m| format!(" {}", paint(ctx, ansi::DIM, &format!("[{m}]"))))
                .unwrap_or_default();
            let desc = dashed(ctx, description.as_deref());
            format!("{head}{label}{model_badge}{desc}\n")
        }
        SubagentInvocation::Message { recipient, preview } => {
            let tail = dashed(ctx, preview.as_deref());
            if ctx.terminal {
                format!(
                    "{} · {recipient}{tail}\n",
                    paint(ctx, &accent, "◈ subagent message")
                )
            } else {
                format!("[subagent] message {recipient}{tail}\n")
            }
        }
    }
}

pub(crate) fn render_subagent_result(ctx: &RenderContext, outcome: &SubagentResult) -> String {
    match outcome {
        SubagentResult::Launched { label } => {
            if ctx.terminal {
                format!(
                    "{} {label} {}\n",
                    paint(ctx, &ctx.tools.accent_fg(), "◈ subagent"),
                    paint(ctx, ansi::DIM, "· launched")
                )
            } else {
                format!("[subagent] {label}: launched\n")
            }
        }
        SubagentResult::Completed {
            label,
            nested_tools,
            summary,
        } => {
            let tools = tools_suffix(*nested_tools);
            let mut out = if ctx.terminal {
                format!(
                    "{} {label} {}\n",
                    paint(ctx, &ctx.tools.ok_fg(), "✓ subagent"),
                    paint(ctx, ansi::DIM, &format!("· done{tools}"))
                )
            } else {
                format!("[subagent] {label}: done{tools}\n")
            };
            push_summary(ctx, &mut out, summary.as_deref());
            out
        }
        SubagentResult::MessageDelivered { recipient, summary } => {
            let mut out = if ctx.terminal {
                format!(
                    "{} · {recipient}\n",
                    paint(ctx, &ctx.tools.ok_fg(), "✓ subagent message")
                )
            } else {
                format!("[subagent] message {recipient}: delivered\n")
            };
            push_summary(ctx, &mut out, summary.as_deref());
            out
        }
        SubagentResult::Failed { label, summary } => {
            let detail = summary
                .as_deref()
                .map(|s| truncate_string(&clean(s), MAX_SUMMARY_CHARS))
                .filter(|s| !s.is_empty())
                .map(|s| format!(": {s}"))
                .unwrap_or_default();
            if ctx.terminal {
                let err = ctx.tools.error_fg();
                format!(
                    "{} {label} {}\n",
                    paint(ctx, &err, "✗ subagent"),
                    paint(ctx, &err, &format!("· failed{detail}"))
                )
            } else {
                format!("[subagent] {label}: failed{detail}\n")
            }
        }
    }
}

fn push_summary(ctx: &RenderContext, out: &mut String, summary: Option<&str>) {
    let Some(preview) = summary
        .map(|s| truncate_string(&clean(s), MAX_SUMMARY_CHARS))
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    out.push_str(&format!("  {}\n", paint(ctx, ansi::DIM, &preview)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::highlight::Highlighter;
    use crate::tool_theme::test_colors;
    use ralph_core::stream::blocks::LaunchMode;
    use ralph_core::stream::{ModelName, SubagentName};

    #[test]
    fn terminal_uses_accent_color_and_plain_has_no_escape_bytes() {
        let highlighter = Highlighter::new();
        let term = RenderContext::terminal(&highlighter).with_tools(test_colors());
        let plain = RenderContext::plain(&highlighter);
        let call = SubagentInvocation::Spawn {
            agent_type: SubagentName::parse("evidence-collector"),
            role: None,
            description: Some("Inspect stream".into()),
            model: ModelName::parse("haiku"),
            launch: LaunchMode::Sync,
        };
        assert!(render_subagent_invocation(&term, &call).starts_with("\x1b[91m◈ subagent"));
        let p_out = render_subagent_invocation(&plain, &call);
        assert!(!p_out.contains('\x1b'), "{p_out:?}");
        assert_eq!(
            p_out,
            "[subagent] evidence-collector [haiku] — Inspect stream\n"
        );
    }
}
