use crate::status_theme::StatusColors;
use ralph_core::chat_draft::Draft;
use ralph_core::chat_pane::{wrap_rows, LogEntry, Pane, MAX_TOASTS};
use ralph_core::status_segments::{Lines, Span};
use ratatui::layout::{Constraint, Layout};
use ratatui::prelude::FromCrossterm;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span as Cell};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use ratatui_textarea::{TextArea, WrapMode};
use unicode_width::UnicodeWidthStr;

const MIN_DRAFT_ROWS: u16 = 1;
const BORDER_ROWS: u16 = 1;
const STATUS_ROWS: u16 = 2;

fn status_line<'a>(spans: &'a [Span], colors: &StatusColors) -> Line<'a> {
    spans
        .iter()
        .map(|span| {
            let weight = if span.bold {
                Modifier::BOLD
            } else {
                Modifier::empty()
            };
            let style = Style::new()
                .fg(Color::from_crossterm(colors.color(span.fg)))
                .bg(Color::from_crossterm(colors.color(span.bg)))
                .add_modifier(weight);
            Cell::styled(span.text.as_str(), style)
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

fn log_lines(pane: &Pane, columns: u16) -> Vec<Line<'static>> {
    pane.log
        .iter()
        .flat_map(|LogEntry::Notice(text)| wrap_rows(text, columns))
        .map(Line::from)
        .collect()
}

pub(super) fn draft_area(draft: &Draft) -> TextArea<'static> {
    lines_area(draft.as_str().lines().map(String::from).collect())
}

pub(super) fn lines_area(lines: Vec<String>) -> TextArea<'static> {
    let mut input = TextArea::from(lines);
    input.set_wrap_mode(WrapMode::WordOrGlyph);
    input.set_cursor_line_style(Style::default());
    input
}

pub(super) fn draw(
    frame: &mut Frame,
    pane: &Pane,
    lines: &Lines,
    colors: &StatusColors,
    input: &TextArea,
) {
    let area = frame.area();
    let room = area.height.saturating_sub(STATUS_ROWS);
    let input_rows = (draft_rows(input, area.width, area.height) + BORDER_ROWS).min(room);
    let toasts = &pane.toasts.as_slice();
    let shown = &toasts[toasts.len().saturating_sub(MAX_TOASTS)..];
    let toast_rows = u16::try_from(shown.len())
        .unwrap_or(0)
        .min(room - input_rows);
    let log = log_lines(pane, area.width);
    let log_rows = u16::try_from(log.len())
        .unwrap_or(u16::MAX)
        .min(room - input_rows - toast_rows);
    let hidden = log.len() - usize::from(log_rows);
    let [prefix, middle, toast_area, input_area, _, suffix] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(log_rows),
        Constraint::Length(toast_rows),
        Constraint::Length(input_rows),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(area);
    let hint = pane.hint.as_deref().unwrap_or_default();
    let frame_block = Block::new()
        .borders(Borders::TOP)
        .title(Line::from(hint).style(Style::new().add_modifier(Modifier::DIM)));
    let draft_area = frame_block.inner(input_area);
    let toast_lines: Vec<Line> = shown
        .iter()
        .skip(shown.len() - usize::from(toast_rows))
        .map(|toast| Line::from(toast.line.fit(area.width)))
        .collect();
    frame.render_widget(status_line(&lines.prefix, colors), prefix);
    frame.render_widget(Paragraph::new(log[hidden..].to_vec()), middle);
    frame.render_widget(Paragraph::new(toast_lines), toast_area);
    frame.render_widget(frame_block, input_area);
    frame.render_widget(input, draft_area);
    frame.render_widget(status_line(&lines.suffix, colors), suffix);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_draft::Draft;
    use ralph_core::chat_pane::{step, Effect, Event, Pane, Size};
    use ralph_core::status_segments::Shade;
    use ratatui::backend::TestBackend;
    use ratatui::style::Modifier;
    use ratatui::Terminal;
    use ratatui_textarea::CursorMove;
    use std::time::Instant;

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
        lines_area(text.lines().map(String::from).collect())
    }

    fn pane(columns: u16, rows: u16) -> Pane {
        Pane::new(Size { columns, rows })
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

    fn shown(terminal: &mut Terminal<TestBackend>, pane: &Pane, input: &TextArea) -> Vec<String> {
        terminal
            .draw(|frame| draw(frame, pane, &lines(), &StatusColors::default(), input))
            .unwrap();
        rows(terminal)
    }

    fn cursor_cell(terminal: &Terminal<TestBackend>) -> Option<usize> {
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .position(|cell| cell.modifier.contains(Modifier::REVERSED))
    }

    fn count(rows: &[String], text: &str) -> usize {
        rows.iter().filter(|row| row.contains(text)).count()
    }

    #[test]
    fn a_status_span_keeps_its_colour_in_the_pane() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let coloured = Lines {
            prefix: vec![Span {
                text: "MODE".into(),
                fg: Shade::ModeIdleFg,
                bg: Shade::ModeIdleBg,
                bold: true,
            }],
            suffix: Vec::new(),
        };
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &pane(80, 24),
                    &coloured,
                    &StatusColors::default(),
                    &input(""),
                )
            })
            .unwrap();
        let cell = &terminal.backend().buffer()[(0, 0)];
        assert_eq!(cell.fg, ratatui::style::Color::Black);
        assert_eq!(cell.bg, ratatui::style::Color::LightGreen);
        assert!(cell.modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn the_suffix_line_stays_on_the_bottom_row_when_the_draft_outgrows_the_pane() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let draft = (0..60).map(|n| format!("line {n}\n")).collect::<String>();
        let rows = shown(&mut terminal, &pane(80, 24), &input(&draft));
        assert!(rows[23].starts_with("SUFFIX"));
        assert!(rows[0].starts_with("PREFIX"));
        assert_eq!(count(&rows, "SUFFIX"), 1);
    }

    #[test]
    fn a_notice_during_a_turn_leaves_one_prefix_and_one_suffix_line() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let (pane, _) = step(pane(80, 24), Event::TurnStarted, Instant::now());
        let (pane, _) = step(
            pane,
            Event::Notice("worker done\nmore".into()),
            Instant::now(),
        );
        let rows = shown(&mut terminal, &pane, &input(""));
        assert_eq!(count(&rows, "PREFIX"), 1);
        assert_eq!(count(&rows, "SUFFIX"), 1);
        assert_eq!(count(&rows, "worker done"), 1);
        assert_eq!(count(&rows, "more"), 1);
    }

    #[test]
    fn a_notice_while_typing_keeps_the_draft_and_the_cursor() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let mut draft = input("hello world");
        draft.move_cursor(CursorMove::End);
        let before = shown(&mut terminal, &pane(80, 24), &draft);
        let at = cursor_cell(&terminal);
        let (noticed, _) = step(pane(80, 24), Event::Notice("saved".into()), Instant::now());
        let after = shown(&mut terminal, &noticed, &draft);
        assert!(at.is_some());
        assert_eq!(cursor_cell(&terminal), at.map(|cell| cell + 80));
        assert_eq!(count(&before, "hello world"), 1);
        assert_eq!(count(&after, "hello world"), 1);
        assert_eq!(count(&after, "saved"), 1);
    }

    #[test]
    fn a_resize_keeps_both_lines_pinned_and_reflows_the_middle() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let draft = input(&"word ".repeat(30));
        let wide = shown(&mut terminal, &pane(80, 24), &draft);
        terminal.backend_mut().resize(30, 12);
        let narrow = shown(&mut terminal, &pane(30, 12), &draft);
        assert_eq!(narrow.len(), 12);
        assert!(narrow[0].starts_with("PREFIX"));
        assert!(narrow[11].starts_with("SUFFIX"));
        assert!(count(&narrow, "word") > count(&wide, "word"));
    }

    #[test]
    fn the_draft_is_not_underlined() {
        let mut terminal = Terminal::new(TestBackend::new(44, 30)).unwrap();
        let draft = lines_area(vec![
            "ok, looking better, but not sold that it's the right look".into(),
        ]);
        shown(&mut terminal, &pane(44, 30), &draft);
        let underlined = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .filter(|cell| cell.modifier.contains(Modifier::UNDERLINED))
            .count();
        assert_eq!(underlined, 0);
    }

    #[test]
    fn ctrl_g_puts_the_edited_text_back_into_the_draft() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let (pane, effects) = step(pane(80, 24), Event::OpenEditor, Instant::now());
        assert_eq!(effects, [Effect::Suspend]);
        let edited = Draft::parse("edited one\nedited two\n").unwrap();
        let (pane, effects) = step(
            pane,
            Event::EditorClosed(Some(edited.clone())),
            Instant::now(),
        );
        assert_eq!(effects, [Effect::SetDraft(edited.clone()), Effect::Draw]);
        let rows = shown(&mut terminal, &pane, &draft_area(&edited));
        assert_eq!(count(&rows, "edited one"), 1);
        assert_eq!(count(&rows, "edited two"), 1);
    }

    #[test]
    fn the_empty_prompt_sits_under_the_prefix_in_one_row() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let rows = shown(&mut terminal, &pane(80, 24), &input(""));
        assert!(rows[1].starts_with('─'), "{rows:#?}");
        assert!(rows[2].trim().is_empty() && rows[3].trim().is_empty());
        assert!(rows[23].starts_with("SUFFIX"));
    }

    #[test]
    fn the_prompt_follows_the_last_notice_not_the_bottom_row() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let (pane, _) = step(pane(80, 24), Event::Notice("a\nb".into()), Instant::now());
        let rows = shown(&mut terminal, &pane, &input("typed"));
        assert_eq!(&rows[1..3], ["a", "b"].map(|row| format!("{row:<80}")));
        assert!(rows[3].starts_with('─'), "{rows:#?}");
        assert!(rows[4].starts_with("typed"));
        assert!(rows[23].starts_with("SUFFIX"));
    }

    #[test]
    fn a_long_notice_line_wraps_to_the_pane_width_and_the_log_counts_its_rows() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let usage = "usage: /thread switch <name> [--auto-merge | --auto-drop] [--model <model>] switches this chat to thread <name>; flags apply only to creation; /thread main returns to main.";
        let refusal = format!("'main' is the main chat, not a thread name.\n{usage}");
        let (pane, _) = step(pane(80, 24), Event::Notice(refusal), Instant::now());
        let rows = shown(&mut terminal, &pane, &input(""));
        let border = rows.iter().position(|row| row.starts_with('─')).unwrap();
        let log = &rows[1..border];
        assert!(log.iter().all(|row| !row.trim().is_empty()), "{rows:#?}");
        let drawn: Vec<&str> = log.iter().flat_map(|row| row.split_whitespace()).collect();
        for word in usage.split_whitespace() {
            assert!(drawn.contains(&word), "{word}: {rows:#?}");
        }
    }
}
