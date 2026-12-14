use crate::highlight::{ThemeConfig, ThemeError};
use crate::render::{wrap_width, TerminalSurface};
use crate::spinner::{Spinner, SpinnerContext, SpinnerSessionInfo};
use crate::stream_processor::{BlockRenderer, OutputBlock};
use crate::ui_theme::UiColors;
use crate::warn::warning_line;
use ralph_core::chunk::ChunkType;
use ralph_core::turn_event::{TurnEvent, TurnSink, Wait};
use ralph_server::subprocess::{write_to, OutputGate, Stream};
use ralph_server::watches::locked;
use std::sync::{Arc, Mutex};
use termimad::crossterm::style::{Color, Colored};

mod thinking;

fn rendered_width() -> usize {
    wrap_width(termimad::terminal_size().0.into())
}

pub(crate) fn rule(color: Option<Color>, width: usize) -> String {
    let line = "―".repeat(width);
    let Some(color) = color else {
        return format!("{line}\n");
    };
    let color = match color {
        Color::Reset => Color::Reset,
        other => termimad::coolor::Color::from(other).into(),
    };
    format!("{}{line}\x1b[39m\n", crate::ansi::fg(Some(color)))
}

pub(crate) fn written(
    event: &TurnEvent,
    rule_color: Option<Color>,
    width: usize,
    renderer: &mut BlockRenderer,
) -> Option<(Stream, String)> {
    match event {
        TurnEvent::Rule => {
            renderer.start_reply();
            Some((Stream::Stdout, rule(rule_color, width)))
        }
        TurnEvent::Warning(message) => Some((Stream::Stderr, warning_line(message))),
        TurnEvent::Blocks(blocks) => Some((Stream::Stdout, renderer.render(blocks))),
        TurnEvent::Stderr(text) => Some((Stream::Stderr, text.clone())),
        TurnEvent::Busy(_) | TurnEvent::Resume(_) | TurnEvent::Idle | TurnEvent::Thinking(_) => {
            None
        }
    }
}

pub(crate) trait ReplyWidth: Send + Sync {
    fn begin(&self);
    fn rendered(&self, cols: usize);
}

fn has_reply_text(blocks: &[OutputBlock]) -> bool {
    blocks.iter().any(|block| {
        matches!(
            block,
            OutputBlock::Text(text) if matches!(
                text.chunk.chunk_type,
                ChunkType::Prose | ChunkType::Code { .. } | ChunkType::Diff
            )
        )
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Spin {
    Fresh(SpinnerContext),
    Restart(SpinnerContext),
    Stop,
}

pub(crate) fn spin(event: &TurnEvent) -> Option<Spin> {
    match event {
        TurnEvent::Busy(wait) => Some(Spin::Fresh(context(*wait))),
        TurnEvent::Resume(wait) => Some(Spin::Restart(context(*wait))),
        TurnEvent::Idle => Some(Spin::Stop),
        _ => None,
    }
}

pub(crate) struct TerminalSink {
    gate: Option<Arc<OutputGate>>,
    ui: UiColors,
    columns: fn() -> usize,
    session: SpinnerSessionInfo,
    spinner: Mutex<Option<Spinner>>,
    renderer: Mutex<BlockRenderer>,
    reply_width: Option<Arc<dyn ReplyWidth>>,
    thinking: Mutex<Option<ralph_core::chat_thinking::rail::Rail>>,
}

impl TerminalSink {
    pub(crate) fn new(
        gate: Option<Arc<OutputGate>>,
        theme: &ThemeConfig,
        columns: fn() -> usize,
    ) -> Result<Self, ThemeError> {
        Self::configured(gate, theme, columns, TerminalSurface::stdout())
    }

    #[cfg(test)]
    pub(crate) fn for_surface(
        gate: Option<Arc<OutputGate>>,
        theme: &ThemeConfig,
        columns: fn() -> usize,
        surface: TerminalSurface,
    ) -> Result<Self, ThemeError> {
        Self::configured(gate, theme, columns, surface)
    }

    fn configured(
        gate: Option<Arc<OutputGate>>,
        theme: &ThemeConfig,
        columns: fn() -> usize,
        surface: TerminalSurface,
    ) -> Result<Self, ThemeError> {
        Ok(TerminalSink {
            gate,
            ui: *theme.ui(),
            columns,
            session: SpinnerSessionInfo::default(),
            spinner: Mutex::new(None),
            renderer: Mutex::new(
                BlockRenderer::new(Some(theme.clone()), surface.has_color())?
                    .with_links(surface.links()),
            ),
            reply_width: None,
            thinking: Mutex::new(None),
        })
    }

    pub(crate) fn plain(theme: &ThemeConfig) -> Result<Self, ThemeError> {
        TerminalSink::new(None, theme, rendered_width)
    }

    pub(crate) fn with_session(self, session: SpinnerSessionInfo) -> Self {
        TerminalSink { session, ..self }
    }

    pub(crate) fn with_reply_width(self, reply_width: Arc<dyn ReplyWidth>) -> Self {
        TerminalSink {
            reply_width: Some(reply_width),
            ..self
        }
    }

    pub(crate) fn with_spec_ui(mut self, spec_ui: bool) -> Self {
        if let Ok(renderer) = self.renderer.get_mut() {
            renderer.set_spec_ui(spec_ui);
        }
        self
    }

    pub(crate) fn with_diagrams(mut self, dir: std::path::PathBuf) -> Self {
        if let Ok(renderer) = self.renderer.get_mut() {
            renderer.set_diagrams(dir, self.ui);
        }
        self
    }

    fn track(&self, event: &TurnEvent) {
        let Some(reply_width) = &self.reply_width else {
            return;
        };
        match event {
            TurnEvent::Busy(Wait::Response) => reply_width.begin(),
            TurnEvent::Blocks(blocks) if has_reply_text(blocks) => {
                reply_width.rendered((self.columns)());
            }
            _ => {}
        }
    }

    fn spinner(&self) -> Spinner {
        Spinner::with_session_context(0, self.session.clone()).with_color(self.ui.spinner)
    }

    fn turn(&self, step: Spin) {
        let mut held = locked(&self.spinner);
        match step {
            Spin::Fresh(context) => {
                held.take();
                held.insert(self.spinner()).start_with_context(context);
            }
            Spin::Restart(context) => held
                .get_or_insert_with(|| self.spinner())
                .start_with_context(context),
            Spin::Stop => {
                if let Some(spinner) = held.as_mut() {
                    spinner.stop();
                }
            }
        }
    }
}

impl TurnSink for TerminalSink {
    fn emit(&self, event: TurnEvent) {
        if self.thinking_event(&event) {
            return;
        }
        self.track(&event);
        if let Some(step) = spin(&event) {
            self.turn(step);
            return;
        }
        let rule_color =
            if matches!(event, TurnEvent::Rule) && !Colored::ansi_color_disabled_memoized() {
                Some(self.ui.rule)
            } else {
                None
            };
        let shown = written(
            &event,
            rule_color,
            (self.columns)(),
            &mut locked(&self.renderer),
        );
        if let Some((stream, text)) = shown {
            write_to(self.gate.as_deref(), stream, &text);
        }
    }
}

pub(crate) fn context(wait: Wait) -> SpinnerContext {
    match wait {
        Wait::Response => SpinnerContext::WaitingForResponse,
        Wait::Memory => SpinnerContext::WaitingForMemory,
        Wait::Thinking => SpinnerContext::Thinking,
        Wait::Tool => SpinnerContext::WaitingForTool,
        Wait::Subagent { count } => SpinnerContext::RunningSubagent(count),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream_processor::OutputBlock;
    use ralph_core::chunk::{ChunkType, ParsedChunk};

    fn renderer() -> BlockRenderer {
        BlockRenderer::new(None, false).unwrap()
    }

    fn prose(content: &str) -> OutputBlock {
        OutputBlock::text(ParsedChunk {
            chunk_type: ChunkType::Prose,
            content: content.to_string(),
        })
    }

    #[derive(Default)]
    struct Widths(Mutex<Vec<usize>>);

    impl ReplyWidth for Widths {
        fn begin(&self) {}

        fn rendered(&self, cols: usize) {
            self.0.lock().unwrap().push(cols);
        }
    }

    #[test]
    fn code_only_reply_records_width() {
        let widths = Arc::new(Widths::default());
        let sink = TerminalSink::for_surface(
            None,
            &ThemeConfig::default(),
            || 77,
            TerminalSurface::NotTty,
        )
        .unwrap()
        .with_reply_width(widths.clone());
        for chunk in [
            ParsedChunk::code("a", None),
            ParsedChunk::diff("+a"),
            ParsedChunk::directive("a", "ask", "b"),
        ] {
            sink.track(&TurnEvent::Blocks(vec![OutputBlock::text(chunk)]));
        }
        assert_eq!(*widths.0.lock().unwrap(), vec![77, 77]);
    }

    #[test]
    fn a_rule_is_the_themed_rule_at_the_width_on_stdout() {
        assert_eq!(
            written(
                &TurnEvent::Rule,
                Some(Color::Rgb { r: 1, g: 2, b: 3 }),
                4,
                &mut renderer()
            ),
            Some((Stream::Stdout, "\x1b[38;2;1;2;3m――――\x1b[39m\n".to_string()))
        );
        assert_eq!(
            written(&TurnEvent::Rule, None, 4, &mut renderer()),
            Some((Stream::Stdout, "――――\n".to_string()))
        );
    }

    #[test]
    fn a_frame_after_a_rule_has_no_row_above() {
        let code = TurnEvent::Blocks(vec![OutputBlock::text(ParsedChunk::code("a\n", None))]);
        let mut fresh = BlockRenderer::new(None, true).unwrap();
        let alone = written(&code, None, 20, &mut fresh);
        let mut used = BlockRenderer::new(None, true).unwrap();
        written(
            &TurnEvent::Blocks(vec![prose("hello\n")]),
            None,
            20,
            &mut used,
        );
        written(&TurnEvent::Rule, None, 20, &mut used);
        assert_eq!(written(&code, None, 20, &mut used), alone);
    }

    #[test]
    fn a_warning_is_a_warning_line_on_stderr() {
        assert_eq!(
            written(
                &TurnEvent::Warning("Turn cancelled.".into()),
                None,
                20,
                &mut renderer()
            ),
            Some((Stream::Stderr, warning_line("Turn cancelled.")))
        );
    }

    #[test]
    fn blocks_render_to_text_on_stdout_and_stderr_passes_through() {
        assert_eq!(
            written(
                &TurnEvent::Blocks(vec![prose("hello\n")]),
                None,
                20,
                &mut renderer()
            ),
            Some((Stream::Stdout, "hello\n".to_string()))
        );
        assert_eq!(
            written(
                &TurnEvent::Stderr("oops\n".into()),
                None,
                20,
                &mut renderer()
            ),
            Some((Stream::Stderr, "oops\n".to_string()))
        );
    }

    #[test]
    fn spinner_events_write_nothing() {
        for event in [
            TurnEvent::Busy(Wait::Response),
            TurnEvent::Resume(Wait::Thinking),
            TurnEvent::Idle,
        ] {
            assert_eq!(written(&event, None, 20, &mut renderer()), None);
        }
    }

    #[test]
    fn busy_starts_a_fresh_spinner_clock() {
        assert_eq!(
            spin(&TurnEvent::Busy(Wait::Memory)),
            Some(Spin::Fresh(SpinnerContext::WaitingForMemory))
        );
    }

    #[test]
    fn resume_restarts_the_spinner_on_the_same_clock() {
        assert_eq!(
            spin(&TurnEvent::Resume(Wait::Tool)),
            Some(Spin::Restart(SpinnerContext::WaitingForTool))
        );
    }

    #[test]
    fn idle_stops_the_spinner() {
        assert_eq!(spin(&TurnEvent::Idle), Some(Spin::Stop));
    }

    #[test]
    fn written_events_leave_the_spinner_alone() {
        assert_eq!(spin(&TurnEvent::Rule), None);
        assert_eq!(spin(&TurnEvent::Blocks(vec![prose("x")])), None);
    }

    #[test]
    fn each_wait_shows_its_spinner_message() {
        assert_eq!(context(Wait::Response), SpinnerContext::WaitingForResponse);
        assert_eq!(context(Wait::Memory), SpinnerContext::WaitingForMemory);
        assert_eq!(context(Wait::Thinking), SpinnerContext::Thinking);
        assert_eq!(context(Wait::Tool), SpinnerContext::WaitingForTool);
        assert_eq!(
            context(Wait::Subagent { count: 1 }),
            SpinnerContext::RunningSubagent(1)
        );
        assert_eq!(
            SpinnerContext::RunningSubagent(1).message(),
            "Running subagent..."
        );
        assert_eq!(
            SpinnerContext::RunningSubagent(2).message(),
            "Running 2 subagents..."
        );
    }

    #[test]
    fn rex_tty_with_no_color_keeps_osc8_links_and_disables_sgr_and_spec_ui() {
        use crate::render::AnsiColor;
        use ralph_core::program_status::{RexBlock, Stdout};
        let block = RexBlock::parse("blk-1");
        let surface = TerminalSurface::resolve(Stdout::Tty, AnsiColor::Disabled, block.as_ref());
        let sink = TerminalSink::for_surface(None, &ThemeConfig::default(), || 80, surface)
            .unwrap()
            .with_spec_ui(true);
        let spec = r#"{"root":"c","elements":{"c":{"type":"Card","props":{"title":"Status","tone":"ok"},"children":[]}}}"#;
        let event = TurnEvent::Blocks(vec![
            prose("See [docs](https://example.com) now"),
            OutputBlock::text(ParsedChunk::code(spec, Some("spec".into()))),
        ]);
        let (_, rendered) = written(&event, None, 80, &mut sink.renderer.lock().unwrap()).unwrap();
        assert!(rendered.contains("\x1b]8;id=ralph-"), "{rendered:?}");
        assert!(
            rendered.contains(";https://example.com\x1b\\"),
            "{rendered:?}"
        );
        assert!(!rendered.contains("\x1b["), "{rendered:?}");
        assert!(rendered.contains("```spec\n"), "{rendered:?}");
        assert!(rendered.contains("\"elements\""), "{rendered:?}");
    }

    #[test]
    fn with_diagrams_configures_renderer_and_plain_omits_diagrams() {
        let dir = tempfile::tempdir().unwrap();
        let configured = TerminalSink::for_surface(
            None,
            &ThemeConfig::default(),
            || 80,
            TerminalSurface::NotTty,
        )
        .unwrap()
        .with_diagrams(dir.path().to_path_buf());
        assert_eq!(
            configured
                .renderer
                .lock()
                .unwrap()
                .render_context()
                .diagrams
                .map(|d| d.dir),
            Some(dir.path())
        );
        let plain = TerminalSink::plain(&ThemeConfig::default()).unwrap();
        assert!(plain
            .renderer
            .lock()
            .unwrap()
            .render_context()
            .diagrams
            .is_none());
    }
}
