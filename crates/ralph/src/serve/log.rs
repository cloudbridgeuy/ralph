use crate::chat::assemble::inked;
use crate::cli::LogDetail;
use crate::highlight::ThemeConfig;
use crate::ui_theme::UiColors;
use chrono::Local;
use ralph_core::code_frame::Columns;
use ralph_core::pane_style::Line;
use ralph_core::serve_log::{log_line, severity, startup, Scope, ServeEvent, Severity};
use std::io::{self, IsTerminal, Write};

#[derive(Clone, Copy)]
pub(crate) struct ServeLog {
    detail: LogDetail,
}
impl ServeLog {
    pub(crate) fn new(detail: LogDetail) -> Self {
        Self { detail }
    }
    fn visible(self, severity: Severity) -> bool {
        match self.detail {
            LogDetail::Quiet => matches!(severity, Severity::Warning | Severity::Failed),
            LogDetail::Events => !matches!(severity, Severity::Frame),
            LogDetail::Frames => true,
        }
    }
    pub(super) fn startup(self) {
        if !self.visible(Severity::Info) {
            return;
        }
        let (width, colors) = surface();
        let _ = write_row(
            &mut io::stderr().lock(),
            &startup(
                ralph_server::chat::serve_proto::VERSION,
                std::process::id(),
                Columns(width.0.min(80)),
            ),
            colors.as_ref(),
        );
    }
    pub(super) fn emit(self, scope: Scope, event: ServeEvent<'_>) {
        if !self.visible(severity(&event)) {
            return;
        }
        let surface = surface();
        self.emit_to(&mut io::stderr().lock(), scope, event, surface);
    }
    fn emit_to(
        self,
        out: &mut impl Write,
        scope: Scope,
        event: ServeEvent<'_>,
        (width, colors): (Columns, Option<UiColors>),
    ) {
        if !self.visible(severity(&event)) {
            return;
        }
        let row = log_line(Local::now().time(), &scope, &event, width);
        let _ = write_row(out, &row, colors.as_ref());
    }
}
fn surface() -> (Columns, Option<UiColors>) {
    let terminal = io::stderr().is_terminal();
    let width = if terminal {
        termimad::crossterm::terminal::size().map_or(80, |(w, _)| w)
    } else {
        u16::MAX
    };
    let colors = (terminal && std::env::var_os("NO_COLOR").is_none())
        .then(|| *ThemeConfig::from_config_and_env().ui());
    (Columns(width), colors)
}
fn write_row(out: &mut impl Write, row: &Line, colors: Option<&UiColors>) -> io::Result<()> {
    out.write_all(format!("{}\n", inked(row, colors)).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn serve_log_modes_and_color_parity() {
        for (mode, expected) in [
            (LogDetail::Quiet, [false, true, true, false]),
            (LogDetail::Events, [true, true, true, false]),
            (LogDetail::Frames, [true, true, true, true]),
        ] {
            let log = ServeLog::new(mode);
            assert_eq!(
                [
                    Severity::Info,
                    Severity::Warning,
                    Severity::Failed,
                    Severity::Frame
                ]
                .map(|severity| log.visible(severity)),
                expected
            );
        }
        let row = log_line(
            Local::now().time(),
            &Scope::Serve,
            &ServeEvent::Listening("/tmp/socket"),
            Columns(40),
        );
        let mut plain = Vec::new();
        let mut color = Vec::new();
        write_row(&mut plain, &row, None).unwrap();
        write_row(&mut color, &row, Some(&UiColors::default())).unwrap();
        assert_eq!(
            crate::frame::strip_ansi(&String::from_utf8(color).unwrap()).as_bytes(),
            plain
        );
    }
}
