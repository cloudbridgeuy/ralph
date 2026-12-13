use super::{locked, Color, Colored, Spin, Stream, TerminalSink, TurnEvent, Wait};
use ralph_core::chat_thinking::{rail::Rail, ThinkingMode, Thought};
use ralph_server::subprocess::write_to;
use std::io::IsTerminal;
use termimad::crossterm::style::{Attribute, SetAttribute};

fn paint(fragment: &str, color: Option<Color>) -> String {
    match color {
        Some(color) => format!(
            "{}{}{}{fragment}{}",
            crate::ansi::fg(Some(color)),
            crate::ansi::DIM,
            SetAttribute(Attribute::Italic),
            crate::ansi::RESET
        ),
        None => fragment.to_string(),
    }
}

impl TerminalSink {
    pub(crate) fn with_thinking(mut self, mode: ThinkingMode) -> Self {
        if std::io::stdout().is_terminal() {
            self.thinking = std::sync::Mutex::new(Some(Rail::new(mode)));
        }
        self
    }

    pub(super) fn thinking_event(&self, event: &TurnEvent) -> bool {
        let mut held = locked(&self.thinking);
        let Some(rail) = held.as_mut() else {
            return matches!(event, TurnEvent::Thinking(_));
        };
        let (text, stop, handled) = match event {
            TurnEvent::Thinking(thought) => {
                (rail.push(thought.clone(), (self.columns)()), true, true)
            }
            TurnEvent::Busy(Wait::Response) => {
                rail.reset();
                (String::new(), false, false)
            }
            TurnEvent::Resume(_) => (rail.pause((self.columns)()), false, false),
            TurnEvent::Blocks(_)
            | TurnEvent::Warning(_)
            | TurnEvent::Rule
            | TurnEvent::Stderr(_) => (rail.push(Thought::End, (self.columns)()), false, false),
            _ => (String::new(), false, false),
        };
        drop(held);
        if !text.is_empty() {
            if stop {
                self.turn(Spin::Stop);
            }
            let color = (!Colored::ansi_color_disabled_memoized()).then_some(self.ui.rule);
            write_to(self.gate.as_deref(), Stream::Stdout, &paint(&text, color));
        }
        handled
    }
}

#[cfg(test)]
mod tests {
    use super::paint;
    use termimad::crossterm::style::Color;

    #[test]
    fn thinking_paint_is_plain_or_dim_italic_rule_color() {
        let fragment = "  │ # [[Word]]\n";
        assert_eq!(paint(fragment, None), fragment);
        let shown = paint(fragment, Some(Color::Blue));
        assert!(shown.contains("\u{1b}[2m"));
        assert!(shown.contains("\u{1b}[3m"));
        assert!(shown.contains(&crate::ansi::fg(Some(Color::Blue))));
        assert!(shown.contains(fragment));
        assert!(shown.ends_with("\u{1b}[0m"));
    }
}
