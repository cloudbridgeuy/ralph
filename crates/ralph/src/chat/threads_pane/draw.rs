use crate::status_theme::StatusColors;
use crate::ui_theme::UiColors;
use ralph_core::code_frame::Columns;
use ralph_core::pane_style::{Line as StyledLine, Pill, Tone};
use ralph_core::status_mode::Mode;
use ralph_core::status_segments::Shade;
use ralph_core::threads_pane::{view, Board};
use ratatui::layout::{Constraint, Layout};
use ratatui::prelude::FromCrossterm;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

pub(super) struct Palette {
    pub(super) ui: UiColors,
    pub(super) status: StatusColors,
}

pub(super) fn draw(frame: &mut Frame<'_>, board: &Board, palette: Option<&Palette>) {
    let area = frame.area();
    if area.width == 0 || area.height == 0 {
        return;
    }
    let rendered = view(board, Columns(area.width), area.height);
    let [header_area, body_area, footer_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(area);

    frame.render_widget(to_line(&rendered.header, palette), header_area);
    let body_lines: Vec<Line<'_>> = rendered
        .body
        .iter()
        .map(|line| to_line(line, palette))
        .collect();
    frame.render_widget(Paragraph::new(body_lines), body_area);
    frame.render_widget(to_line(&rendered.footer, palette), footer_area);
}

fn to_line<'a>(line: &'a StyledLine, palette: Option<&Palette>) -> Line<'a> {
    line.0
        .iter()
        .map(|part| Span::styled(part.text.as_str(), style_for(part.tone, palette)))
        .collect()
}

fn style_for(tone: Tone, palette: Option<&Palette>) -> Style {
    let Some(palette) = palette else {
        return Style::default();
    };
    match tone {
        Tone::Plain => Style::new(),
        Tone::Dim => Style::new().fg(Color::from_crossterm(palette.ui.rule)),
        Tone::Title => Style::new()
            .fg(Color::from_crossterm(palette.ui.ask_header))
            .add_modifier(Modifier::BOLD),
        Tone::Done => Style::new().fg(Color::from_crossterm(palette.ui.ask_ok)),
        Tone::Attention | Tone::Warning => {
            Style::new().fg(Color::from_crossterm(palette.ui.warning))
        }
        Tone::Blocked | Tone::Failed => {
            Style::new().fg(Color::from_crossterm(palette.ui.ask_error))
        }
        Tone::Active => Style::new().fg(Color::from_crossterm(palette.ui.spinner)),
        Tone::Pill(Pill::Ask) => Style::new()
            .fg(Color::from_crossterm(palette.ui.warning))
            .add_modifier(Modifier::BOLD),
        Tone::Pill(Pill::Mode(mode)) => {
            let (fg, bg) = mode_shades(mode);
            Style::new()
                .fg(Color::from_crossterm(palette.status.color(fg)))
                .bg(Color::from_crossterm(palette.status.color(bg)))
                .add_modifier(Modifier::BOLD)
        }
    }
}

fn mode_shades(mode: Mode) -> (Shade, Shade) {
    match mode {
        Mode::Hold => (Shade::ModeHoldFg, Shade::ModeHoldBg),
        Mode::Nap => (Shade::ModeNapFg, Shade::ModeNapBg),
        Mode::Inbox => (Shade::ModeInboxFg, Shade::ModeInboxBg),
        Mode::Work => (Shade::ModeWorkFg, Shade::ModeWorkBg),
        Mode::Idle => (Shade::ModeIdleFg, Shade::ModeIdleBg),
    }
}
