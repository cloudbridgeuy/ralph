use ralph_core::status_segments::{Lines, Span};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span as Cell};
use ratatui::widgets::{Block, Borders};
use ratatui::Frame;
use ratatui_textarea::TextArea;
use unicode_width::UnicodeWidthStr;

const MIN_DRAFT_ROWS: u16 = 3;
const BORDER_ROWS: u16 = 1;
const STATUS_ROWS: u16 = 2;

fn status_line(spans: &[Span]) -> Line<'_> {
    spans
        .iter()
        .map(|span| {
            let weight = if span.bold {
                Modifier::BOLD
            } else {
                Modifier::empty()
            };
            Cell::styled(span.text.as_str(), Style::new().add_modifier(weight))
        })
        .collect()
}

fn draft_rows(input: &TextArea, columns: u16, rows: u16) -> u16 {
    let columns = usize::from(columns.max(1));
    let wrapped: usize = input
        .lines()
        .iter()
        .map(|line| line.width().div_ceil(columns).max(1))
        .sum();
    let wanted = u16::try_from(wrapped).unwrap_or(u16::MAX);
    wanted
        .max(MIN_DRAFT_ROWS)
        .min((rows / 3).max(MIN_DRAFT_ROWS))
}

pub(super) fn draw(frame: &mut Frame, lines: &Lines, input: &TextArea) {
    let area = frame.area();
    let room = area.height.saturating_sub(STATUS_ROWS);
    let input_rows = (draft_rows(input, area.width, area.height) + BORDER_ROWS).min(room);
    let [prefix, _middle, input_area, suffix] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(input_rows),
        Constraint::Length(1),
    ])
    .areas(area);
    let frame_block = Block::new().borders(Borders::TOP);
    let draft_area = frame_block.inner(input_area);
    frame.render_widget(status_line(&lines.prefix), prefix);
    frame.render_widget(frame_block, input_area);
    frame.render_widget(input, draft_area);
    frame.render_widget(status_line(&lines.suffix), suffix);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::status_segments::Shade;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use ratatui_textarea::WrapMode;

    fn span(text: &str) -> Span {
        Span {
            text: text.into(),
            fg: Shade::BaseBg,
            bg: Shade::BaseBg,
            bold: false,
        }
    }

    fn lines() -> Lines {
        Lines {
            prefix: vec![span("PREFIX")],
            suffix: vec![span("SUFFIX")],
        }
    }

    fn input(text: &str) -> TextArea<'static> {
        let mut input = TextArea::from(text.lines().map(String::from).collect::<Vec<_>>());
        input.set_wrap_mode(WrapMode::WordOrGlyph);
        input
    }

    fn rows(terminal: &Terminal<TestBackend>) -> Vec<String> {
        let buffer = terminal.backend().buffer();
        let width = usize::from(buffer.area.width);
        buffer
            .content()
            .chunks(width)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect())
            .collect()
    }

    fn shown(terminal: &mut Terminal<TestBackend>, input: &TextArea) -> Vec<String> {
        terminal.draw(|frame| draw(frame, &lines(), input)).unwrap();
        rows(terminal)
    }

    #[test]
    fn the_suffix_line_stays_on_the_bottom_row_when_the_draft_outgrows_the_pane() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let draft = (0..60).map(|n| format!("line {n}\n")).collect::<String>();
        let rows = shown(&mut terminal, &input(&draft));
        assert!(rows[23].starts_with("SUFFIX"));
        assert!(rows[0].starts_with("PREFIX"));
        assert_eq!(rows.iter().filter(|row| row.contains("SUFFIX")).count(), 1);
    }
}
