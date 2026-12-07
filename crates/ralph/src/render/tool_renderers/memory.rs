use ralph_core::stream::blocks::{call_line, result_lines, Ink, MemoryCall, Span};
use termimad::crossterm::style::Color;

use super::context::{ansi, RenderContext};

pub fn render_memory_invocation(
    ctx: &RenderContext,
    call: &MemoryCall,
    memory_ref: Option<Color>,
) -> String {
    let marker = if ctx.terminal {
        format!("{}●{} ", ctx.tools.name_fg(), ansi::RESET)
    } else {
        "> ".to_string()
    };
    let line = call_line(call, ctx.width.saturating_sub(2));
    format!("{marker}{}\n", paint(ctx, &line, memory_ref))
}

pub fn render_memory_result(
    ctx: &RenderContext,
    call: &MemoryCall,
    is_error: bool,
    content: Option<&str>,
    memory_ref: Option<Color>,
) -> String {
    result_lines(call, is_error, content, ctx.width)
        .iter()
        .map(|line| paint(ctx, line, memory_ref) + "\n")
        .collect()
}

fn paint(ctx: &RenderContext, line: &[Span], memory_ref: Option<Color>) -> String {
    line.iter()
        .map(|Span { ink, text }| {
            let style = match ink {
                _ if !ctx.terminal => String::new(),
                Ink::Tool => ctx.tools.name_fg(),
                Ink::Args => ctx.tools.args_fg(),
                Ink::Id => ansi::fg(memory_ref),
                Ink::Dim => ansi::DIM.to_string(),
                Ink::Match => ansi::BOLD.to_string(),
                Ink::Error => ctx.tools.error_fg(),
                Ink::Plain => String::new(),
            };
            match style.as_str() {
                "" => text.clone(),
                style => format!("{style}{text}{}", ansi::RESET),
            }
        })
        .collect()
}
