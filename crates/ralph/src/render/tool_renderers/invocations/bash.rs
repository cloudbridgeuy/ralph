use ralph_core::code_frame::Label;
use ralph_core::shell_format::format_command;

use crate::render::code_frame::{body_width, framed, without_line_end};
use crate::render::tool_renderers::context::{ansi, RenderContext};

pub fn render_bash_invocation(ctx: &RenderContext, command: &str) -> String {
    render_shell(ctx, ShellKind::Bash, command)
}

pub(crate) enum ShellKind {
    Bash,
    Agy,
}

impl ShellKind {
    fn label(self) -> &'static str {
        match self {
            Self::Bash => "Bash",
            Self::Agy => "Shell",
        }
    }
}

pub(crate) fn render_shell(ctx: &RenderContext, kind: ShellKind, command: &str) -> String {
    let label = kind.label();
    let formatted = format_command(command, body_width(ctx));
    let command = formatted.as_deref().unwrap_or(command);
    let is_multiline = command.contains('\n');

    if ctx.terminal {
        let mut output = String::new();
        output.push_str(&format!(
            "{}▶ {label}{}\n",
            ctx.tools.name_fg(),
            ansi::RESET
        ));

        if is_multiline {
            let highlighted = ctx
                .highlighter
                .highlight_foreground(without_line_end(command), Some("sh"));
            output.push_str(&framed(ctx, &Label::Language("sh"), &highlighted));
        } else {
            output.push_str("  ");
            let highlighted = ctx.highlighter.highlight_foreground(command, Some("sh"));
            let trimmed = highlighted.trim_end_matches(ansi::RESET);
            output.push_str(trimmed);
            output.push_str(&format!("{}\n", ansi::RESET));
        }

        output
    } else if is_multiline {
        let mut output = String::new();
        output.push_str(&format!("> {label}\n```sh\n"));
        output.push_str(command);
        if !command.ends_with('\n') {
            output.push('\n');
        }
        output.push_str("```\n");
        output
    } else {
        format!("> {label}\n  {}\n", command)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::highlight::Highlighter;

    #[test]
    fn plain_context_has_no_escape_byte() {
        let highlighter = Highlighter::new();
        let ctx = RenderContext::plain(&highlighter);
        assert!(!render_bash_invocation(&ctx, "ls -la").contains('\x1b'));
        assert!(!render_bash_invocation(&ctx, "ls\npwd").contains('\x1b'));
    }
}
