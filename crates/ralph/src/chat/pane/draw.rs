use crate::status_theme::StatusColors;
use ralph_core::chat_command::leading_command;
#[cfg(test)]
use ralph_core::chat_draft::Draft;
use ralph_core::chat_hold_progress::{rows as progress_rows, Layout as HoldLayout, Role, Row};
use ralph_core::chat_pane::Pane;
use ralph_core::status_segments::Span;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::prelude::FromCrossterm;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span as Cell};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use ratatui_textarea::{TextArea, WrapMode};
use termimad::crossterm::style::Color as CrosstermColor;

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

#[cfg(test)]
pub(super) fn draft_area(draft: &Draft) -> TextArea<'static> {
    lines_area(draft.as_str().lines().map(String::from).collect())
}

pub(super) fn lines_area(lines: Vec<String>) -> TextArea<'static> {
    let mut input = TextArea::from(lines);
    input.set_wrap_mode(WrapMode::WordOrGlyph);
    input.set_cursor_line_style(Style::default());
    input
}

pub(super) fn search_area(query: &str, hit: Option<&str>) -> TextArea<'static> {
    let mut lines = vec![format!("search: {}", query.replace(['\r', '\n'], " "))];
    lines.extend(hit.unwrap_or("no match").split('\n').map(str::to_string));
    let mut input = lines_area(lines);
    input.move_cursor(ratatui_textarea::CursorMove::End);
    input
}

pub(super) struct Chrome<'a> {
    pub(super) status: &'a [Span],
    pub(super) footer: &'a str,
    pub(super) colors: &'a StatusColors,
    pub(super) leading: CrosstermColor,
}

pub(super) fn draw(frame: &mut Frame, pane: &Pane, chrome: &Chrome, input: &TextArea) {
    let area = frame.area();
    let held = held_rows(pane);
    let [status_area, draft_area, held_area, footer_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(held.len() as u16),
        Constraint::Length(1),
    ])
    .areas(area);
    frame.render_widget(status_line(chrome.status, chrome.colors), status_area);
    frame.render_widget(
        Paragraph::new(held.into_iter().map(held_line).collect::<Vec<_>>()),
        held_area,
    );
    frame.render_widget(
        Line::styled(chrome.footer, Style::new().add_modifier(Modifier::DIM)),
        footer_area,
    );
    if pane.kept.is_open() {
        frame.render_widget(
            Paragraph::new(
                pane.kept
                    .rows(draft_area.width, draft_area.height)
                    .join("\n"),
            ),
            draft_area,
        );
    } else {
        frame.render_widget(input, draft_area);
        paint_leading(frame.buffer_mut(), draft_area, input, chrome.leading);
    }
}

fn held_line(row: Row) -> Line<'static> {
    row.into_iter()
        .map(|part| match part.role {
            Role::Name => Cell::styled(part.text, Style::new().add_modifier(Modifier::BOLD)),
            Role::Detail => Cell::styled(part.text, Style::new().add_modifier(Modifier::DIM)),
            Role::Update => Cell::raw(part.text),
        })
        .collect()
}

pub(super) fn held_rows(pane: &Pane) -> Vec<Row> {
    pane.held_workers.as_ref().map_or_else(Vec::new, |held| {
        progress_rows(
            &held.workers,
            held.wait.since().elapsed().as_secs(),
            HoldLayout {
                width: usize::from(pane.size.columns),
                slots: usize::from(pane.size.rows.saturating_sub(3).min(4)),
                color: false,
                now: chrono::Utc::now(),
            },
        )
    })
}

fn paint_leading(buffer: &mut Buffer, area: Rect, input: &TextArea, color: CrosstermColor) {
    if input.scroll_offset().0 != 0 {
        return;
    }
    let text = input.lines().join("\n");
    let Some(token) = leading_command(&text) else {
        return;
    };
    let row = text[..token.start].matches('\n').count();
    let Some(y) = u16::try_from(row)
        .ok()
        .filter(|row| *row < area.height)
        .map(|row| area.y + row)
    else {
        return;
    };
    let style = Style::new()
        .fg(Color::from_crossterm(color))
        .add_modifier(Modifier::BOLD);
    let blank = |x: &u16| buffer[(*x, y)].symbol().trim().is_empty();
    let cells: Vec<u16> = (area.left()..area.right())
        .skip_while(blank)
        .take_while(|x| !blank(x))
        .collect();
    for x in cells {
        buffer[(x, y)].set_style(style);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_draft::Draft;
    use ralph_core::chat_pane::{step, Effect, Event, Pane, Size, ToastLine};
    use ralph_core::status_segments::Shade;
    use ratatui::backend::TestBackend;
    use ratatui::style::Modifier;
    use ratatui::Terminal;
    use ratatui_textarea::CursorMove;
    use std::time::Instant;

    const LEADING: CrosstermColor = CrosstermColor::Rgb {
        r: 17,
        g: 34,
        b: 51,
    };

    fn leading_cells(terminal: &Terminal<TestBackend>, row: u16) -> String {
        let buffer = terminal.backend().buffer();
        let painted = Style::new()
            .fg(Color::Rgb(17, 34, 51))
            .add_modifier(Modifier::BOLD);
        (0..buffer.area.width)
            .map(|x| &buffer[(x, row)])
            .filter(|cell| {
                cell.fg == painted.fg.unwrap_or_default() && cell.modifier.contains(Modifier::BOLD)
            })
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn a_leading_command_or_worker_address_is_bold_in_the_leading_colour() {
        for (text, row, token) in [
            ("/help me now", 1, "/help"),
            ("  @GUZ-1 run the tests", 1, "@GUZ-1"),
            ("\n/thread switch x", 2, "/thread"),
        ] {
            let mut terminal = Terminal::new(TestBackend::new(44, 30)).unwrap();
            let rows = shown(&mut terminal, &pane(44, 30), &input(text));
            assert_eq!(leading_cells(&terminal, row), token, "{rows:#?}");
            for other in (1..30).filter(|other| *other != row) {
                assert_eq!(leading_cells(&terminal, other), "", "{rows:#?}");
            }
        }
    }

    #[test]
    fn text_without_a_leading_command_keeps_the_plain_style() {
        for text in ["/tmp/x", "hi /help", "me@example.com", "hello", ""] {
            let mut terminal = Terminal::new(TestBackend::new(44, 30)).unwrap();
            shown(&mut terminal, &pane(44, 30), &input(text));
            assert_eq!(leading_cells(&terminal, 1), "", "{text}");
        }
    }

    fn span(text: &str) -> Span {
        Span {
            text: text.into(),
            fg: Shade::BaseBg,
            bg: Shade::BaseBg,
            bold: false,
        }
    }

    fn status() -> Vec<Span> {
        vec![span("STATUS")]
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
        shown_with(terminal, pane, input, "FOOTER")
    }

    fn shown_with(
        terminal: &mut Terminal<TestBackend>,
        pane: &Pane,
        input: &TextArea,
        footer: &str,
    ) -> Vec<String> {
        let chrome = Chrome {
            status: &status(),
            footer,
            colors: &StatusColors::default(),
            leading: LEADING,
        };
        terminal
            .draw(|frame| draw(frame, pane, &chrome, input))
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
        let coloured = vec![Span {
            text: "MODE".into(),
            fg: Shade::ModeIdleFg,
            bg: Shade::ModeIdleBg,
            bold: true,
        }];
        terminal
            .draw(|frame| {
                let chrome = Chrome {
                    status: &coloured,
                    footer: "",
                    colors: &StatusColors::default(),
                    leading: LEADING,
                };
                draw(frame, &pane(80, 24), &chrome, &input(""))
            })
            .unwrap();
        let cell = &terminal.backend().buffer()[(0, 0)];
        assert_eq!(cell.fg, ratatui::style::Color::Black);
        assert_eq!(cell.bg, ratatui::style::Color::LightGreen);
        assert!(cell.modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn the_status_line_stays_on_the_top_row_when_the_draft_outgrows_the_pane() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let draft = (0..60).map(|n| format!("line {n}\n")).collect::<String>();
        let rows = shown(&mut terminal, &pane(80, 24), &input(&draft));
        assert!(rows[0].starts_with("STATUS"));
        assert_eq!(count(&rows, "STATUS"), 1);
    }

    #[test]
    fn a_notice_during_a_turn_leaves_one_status_line() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let (pane, _) = step(pane(80, 24), Event::TurnStarted, Instant::now());
        let (pane, _) = step(
            pane,
            Event::Notice("worker done\nmore".into()),
            Instant::now(),
        );
        let footer = pane.footer(
            &Default::default(),
            ralph_core::chat_edit_mode::PromptMode::Emacs,
            ralph_core::chat_pane::HoldInput::Empty,
        );
        let rows = shown_with(&mut terminal, &pane, &input(""), &footer);
        assert_eq!(count(&rows, "STATUS"), 1);
        assert_eq!(count(&rows, "worker done"), 1);
        assert_eq!(count(&rows, "more"), 0);
    }

    #[test]
    fn a_notice_takes_no_row_between_the_draft_and_the_suffix_line() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let (pane, _) = step(pane(80, 24), Event::Notice("notice".into()), Instant::now());
        let rows = shown_with(&mut terminal, &pane, &input("typed"), "FOOTER");
        assert!(rows[1].starts_with("typed"), "{rows:#?}");
        assert!(
            rows[2..23].iter().all(|row| row.trim().is_empty()),
            "{rows:#?}"
        );
        assert!(rows[23].starts_with("FOOTER"), "{rows:#?}");
    }

    #[test]
    fn a_notice_while_typing_keeps_the_draft_and_the_cursor() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let mut draft = input("hello world");
        draft.move_cursor(CursorMove::End);
        let before = shown(&mut terminal, &pane(80, 24), &draft);
        let at = cursor_cell(&terminal);
        let (noticed, _) = step(pane(80, 24), Event::Notice("saved".into()), Instant::now());
        let footer = noticed.footer(
            &Default::default(),
            ralph_core::chat_edit_mode::PromptMode::Emacs,
            ralph_core::chat_pane::HoldInput::Empty,
        );
        let after = shown_with(&mut terminal, &noticed, &draft, &footer);
        assert!(at.is_some());
        assert_eq!(cursor_cell(&terminal), at);
        assert_eq!(count(&before, "hello world"), 1);
        assert_eq!(count(&after, "hello world"), 1);
        assert_eq!(count(&after, "saved"), 1);
    }

    #[test]
    fn a_resize_keeps_the_status_line_pinned_and_reflows_the_middle() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let draft = input(&"word ".repeat(30));
        let wide = shown(&mut terminal, &pane(80, 24), &draft);
        terminal.backend_mut().resize(30, 12);
        let narrow = shown(&mut terminal, &pane(30, 12), &draft);
        assert_eq!(narrow.len(), 12);
        assert!(narrow[0].starts_with("STATUS"));
        assert!(count(&narrow, "word") > count(&wide, "word"));
    }

    #[test]
    fn the_key_hint_footer_sits_dim_on_the_last_row() {
        let hints = "Enter send · Ctrl+J newline · Ctrl+G editor · Ctrl+D quit";
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let rows = shown_with(&mut terminal, &pane(80, 24), &input("typed"), hints);
        assert!(rows[1].starts_with("typed"), "{rows:#?}");
        assert!(rows[23].starts_with(hints), "{rows:#?}");
        assert!(
            rows[2..23].iter().all(|row| row.trim().is_empty()),
            "{rows:#?}"
        );
        assert!(rows.iter().all(|row| !row.starts_with('─')), "{rows:#?}");
        let cell = &terminal.backend().buffer()[(0, 23)];
        assert!(cell.modifier.contains(Modifier::DIM));
    }

    fn fifteen_lines() -> TextArea<'static> {
        let text: Vec<String> = (1..=15).map(|n| format!("draft-line-{n:02}")).collect();
        let mut draft = input(&text.join("\n"));
        draft.move_cursor(CursorMove::Bottom);
        draft.move_cursor(CursorMove::End);
        draft
    }

    #[test]
    fn a_fifteen_line_draft_fills_the_rows_between_the_status_line_and_the_footer() {
        for (columns, height) in [(44u16, 30u16), (80, 24), (80, 10)] {
            let mut terminal = Terminal::new(TestBackend::new(columns, height)).unwrap();
            let rows = shown(&mut terminal, &pane(columns, height), &fifteen_lines());
            let last = usize::from(height) - 1;
            assert!(rows[0].starts_with("STATUS"), "{rows:#?}");
            assert!(rows[last].starts_with("FOOTER"), "{rows:#?}");
            let first = 15usize.saturating_sub(last - 1) + 1;
            let wanted: Vec<String> = (first..=15).map(|n| format!("draft-line-{n:02}")).collect();
            let drawn: Vec<String> = rows[1..last]
                .iter()
                .map(|row| row.trim_end().to_string())
                .filter(|row| !row.is_empty())
                .collect();
            assert_eq!(drawn, wanted, "{rows:#?}");
            let end = rows.iter().position(|row| row.starts_with("draft-line-15"));
            let end = end.unwrap_or_default();
            let cursor = end * usize::from(columns) + "draft-line-15".len();
            assert_eq!(cursor_cell(&terminal), Some(cursor), "{rows:#?}");
        }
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
    fn the_empty_draft_row_has_no_marker_and_the_cursor_at_column_zero() {
        let mut terminal = Terminal::new(TestBackend::new(44, 30)).unwrap();
        let rows = shown(&mut terminal, &pane(44, 30), &input(""));
        assert!(rows[1].trim().is_empty(), "{rows:#?}");
        assert!(rows[29].starts_with("FOOTER"), "{rows:#?}");
        assert_eq!(cursor_cell(&terminal), Some(44));
    }

    #[test]
    fn a_wrapped_draft_starts_each_row_at_column_zero_and_keeps_its_cursor() {
        let text =
            "ok, looking better, but not sold that it's the right look for a narrow terminal";
        let mut terminal = Terminal::new(TestBackend::new(44, 30)).unwrap();
        let mut draft = input(text);
        draft.move_cursor(CursorMove::End);
        let rows = shown(&mut terminal, &pane(44, 30), &draft);
        assert!(rows[29].starts_with("FOOTER"), "{rows:#?}");
        let drawn: Vec<&String> = rows[1..]
            .iter()
            .take_while(|row| !row.trim().is_empty())
            .collect();
        assert!(drawn.len() >= 2, "{rows:#?}");
        assert!(drawn[0].starts_with("ok,"), "{rows:#?}");
        assert!(drawn.iter().all(|row| !row.starts_with(' ')), "{rows:#?}");
        let words: Vec<&str> = drawn
            .iter()
            .flat_map(|row| row.split_whitespace())
            .collect();
        assert_eq!(words, text.split_whitespace().collect::<Vec<_>>());
        let last = drawn[drawn.len() - 1].trim_end();
        let cursor = drawn.len() * 44 + last.chars().count();
        assert_eq!(cursor_cell(&terminal), Some(cursor), "{rows:#?}");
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
    fn the_empty_draft_sits_under_the_status_line_with_the_footer_on_the_last_row() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let rows = shown(&mut terminal, &pane(80, 24), &input(""));
        assert!(
            rows[1..23].iter().all(|row| row.trim().is_empty()),
            "{rows:#?}"
        );
        assert!(rows[23].starts_with("FOOTER"), "{rows:#?}");
        assert_eq!(cursor_cell(&terminal), Some(80));
    }

    #[test]
    fn the_reader_preserves_the_passing_footer() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let (pane, _) = step(pane(80, 24), Event::Notice("a\nb".into()), Instant::now());
        let (mut pane, _) = step(
            pane,
            Event::Passing(ToastLine::first_line("saved").unwrap()),
            Instant::now(),
        );
        let footer = pane.footer(
            &Default::default(),
            ralph_core::chat_edit_mode::PromptMode::Emacs,
            ralph_core::chat_pane::HoldInput::Empty,
        );
        let rows = shown_with(&mut terminal, &pane, &input("typed"), &footer);
        assert!(rows[1].starts_with("typed"), "{rows:#?}");
        assert!(
            rows[2..23].iter().all(|row| row.trim().is_empty()),
            "{rows:#?}"
        );
        assert!(rows[23].starts_with("saved"), "{rows:#?}");
        pane.kept.open(None);
        let rows = shown_with(&mut terminal, &pane, &input("typed"), &footer);
        assert!(rows[1].starts_with("a"), "{rows:#?}");
        assert!(rows[2].starts_with("b"), "{rows:#?}");
        assert!(rows[23].starts_with("saved"), "{rows:#?}");
        assert_eq!(cursor_cell(&terminal), None);
    }

    #[test]
    fn a_wrapped_draft_keeps_the_footer_on_the_last_row() {
        let mut terminal = Terminal::new(TestBackend::new(44, 30)).unwrap();
        let mut draft = input(&"word ".repeat(12));
        draft.move_cursor(CursorMove::End);
        let rows = shown(&mut terminal, &pane(44, 30), &draft);
        assert!(rows[1].starts_with("word"), "{rows:#?}");
        assert!(rows[2].starts_with("word"), "{rows:#?}");
        assert!(rows[3].trim().is_empty(), "{rows:#?}");
        assert!(rows[29].starts_with("FOOTER"), "{rows:#?}");
    }

    #[test]
    fn a_long_notice_wraps_in_the_reader() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let usage = "usage: /thread switch <name> [--auto-merge | --auto-drop] [--model <model>] switches this chat to thread <name>; flags apply only to creation; /thread main returns to main.";
        let refusal = format!("'main' is the main chat, not a thread name.\n{usage}");
        let (mut pane, _) = step(pane(80, 24), Event::Notice(refusal), Instant::now());
        pane.kept.open(None);
        let rows = shown(&mut terminal, &pane, &input(""));
        assert!(rows[23].starts_with("FOOTER"), "{rows:#?}");
        let log: Vec<&String> = rows[1..23]
            .iter()
            .take_while(|row| !row.trim().is_empty())
            .collect();
        assert!(!log.is_empty(), "{rows:#?}");
        assert!(log.iter().all(|row| !row.trim().is_empty()), "{rows:#?}");
        let drawn: Vec<&str> = log.iter().flat_map(|row| row.split_whitespace()).collect();
        for word in usage.split_whitespace() {
            assert!(drawn.contains(&word), "{word}: {rows:#?}");
        }
    }

    fn workers(count: usize) -> Vec<ralph_core::chat_hold_progress::HoldProgress> {
        (1..=count)
            .map(|n| ralph_core::chat_hold_progress::HoldProgress {
                id: ralph_core::worker::WorkerId::parse(&format!("W{n}")).unwrap(),
                harness: ralph_core::worker::HarnessId::Codex,
                model: None,
                activity: None,
                rebase: None,
                commits: None,
                status: None,
            })
            .collect()
    }

    fn holding(columns: u16, height: u16, count: usize) -> Pane {
        use ralph_core::chat_hold::HoldFilter;
        use ralph_core::chat_pane::HoldWait;

        let since = Instant::now();
        let (pane, _) = step(
            pane(columns, height),
            Event::HoldStarted(HoldWait::Report {
                filter: HoldFilter::Any,
                since,
            }),
            since,
        );
        step(pane, Event::HeldWorkers(workers(count)), since).0
    }

    fn shown_with_draft_footer(
        terminal: &mut Terminal<TestBackend>,
        pane: &Pane,
        draft: &TextArea,
    ) -> Vec<String> {
        let footer = pane.footer(
            &Default::default(),
            ralph_core::chat_edit_mode::PromptMode::Emacs,
            ralph_core::chat_pane::HoldInput::Draft,
        );
        shown_with(terminal, pane, draft, &footer)
    }

    #[test]
    fn held_rows_style_names_facts_updates_ages_and_summary() {
        let mut workers = workers(3);
        workers[0].status = Some(ralph_core::chat_hold_progress::HeldStatus {
            at: "9999-01-01T00:00:00Z".into(),
            text: "Fixing tests".into(),
        });
        let (pane, _) = step(
            holding(80, 6, 3),
            Event::HeldWorkers(workers),
            Instant::now(),
        );
        let mut terminal = Terminal::new(TestBackend::new(80, 6)).unwrap();
        let rows = shown(&mut terminal, &pane, &input(""));
        assert!(rows[2].starts_with("W1 · held "), "{rows:#?}");
        assert!(rows[2].trim_end().ends_with(" · codex"), "{rows:#?}");
        assert!(rows[3].starts_with("  Fixing tests · 0s ago"), "{rows:#?}");
        assert!(rows[4].starts_with("+2 more"), "{rows:#?}");
        let header_len = rows[2].trim_end().chars().count() as u16;
        let buffer = terminal.backend().buffer();
        for (row, start, end, modifier) in [
            (2, 0, 2, Modifier::BOLD),
            (2, 2, header_len, Modifier::DIM),
            (3, 0, 14, Modifier::empty()),
            (3, 14, 23, Modifier::DIM),
            (4, 0, 7, Modifier::DIM),
        ] {
            for x in start..end {
                let cell = &buffer[(x, row)];
                assert_eq!(cell.modifier, modifier, "cell ({x}, {row})");
                assert_eq!(cell.fg, Color::Reset, "cell ({x}, {row})");
                assert_eq!(cell.bg, Color::Reset, "cell ({x}, {row})");
            }
        }
    }

    #[test]
    fn held_workers_fit_above_footer_and_preserve_draft() {
        for (width, height) in [(44, 30), (80, 24), (120, 24)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let draft = input("first line\nsecond line");
            let rows = shown_with_draft_footer(&mut terminal, &holding(width, height, 4), &draft);
            assert!(rows[1].starts_with("first line"), "{rows:#?}");
            assert!(rows[2].starts_with("second line"), "{rows:#?}");
            for n in 1..=4 {
                assert!(
                    rows[usize::from(height) - 6 + n].starts_with(&format!("W{n} · held")),
                    "{rows:#?}"
                );
            }
            assert_eq!(
                rows[usize::from(height) - 1].trim_end(),
                "holding any report · Ctrl-C clears draft"
            );
        }
    }

    #[test]
    fn held_workers_overflow_and_short_height_preserve_input() {
        for (height, expected) in [(8, "+2 more"), (4, "+5 more"), (3, "")] {
            let mut terminal = Terminal::new(TestBackend::new(80, height)).unwrap();
            let rows = shown(&mut terminal, &holding(80, height, 5), &input("draft"));
            assert!(rows[1].starts_with("draft"), "{rows:#?}");
            assert!(rows[usize::from(height) - 1].starts_with("FOOTER"));
            if !expected.is_empty() {
                assert!(
                    rows[usize::from(height) - 2].starts_with(expected),
                    "{rows:#?}"
                );
            } else {
                assert_eq!(count(&rows, "held"), 0);
            }
        }
    }

    #[test]
    fn held_rows_clear_on_resize_end_and_question_without_losing_draft() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let draft = input("draft\nmore");
        let pane = holding(80, 24, 4);
        let before = shown_with_draft_footer(&mut terminal, &pane, &draft);
        assert_eq!(count(&before, "held"), 4);
        terminal.backend_mut().resize(44, 8);
        let (pane, _) = step(
            pane,
            Event::Resized(Size {
                columns: 44,
                rows: 8,
            }),
            Instant::now(),
        );
        let shrunk = shown(&mut terminal, &pane, &draft);
        assert!(shrunk[1].starts_with("draft"), "{shrunk:#?}");
        assert!(shrunk[2].starts_with("more"), "{shrunk:#?}");
        let (asked, _) = step(
            pane.clone(),
            Event::Asked(ralph_core::chat_pair::QuestionKind::YesNo),
            Instant::now(),
        );
        let question = shown_with_draft_footer(&mut terminal, &asked, &draft);
        assert_eq!(count(&question, "held"), 0);
        assert_eq!(count(&question, "holding any report"), 0);
        assert!(question[1].starts_with("draft"));
        let (ended, _) = step(pane, Event::HoldEnded, Instant::now());
        let cleared = shown_with_draft_footer(&mut terminal, &ended, &draft);
        assert_eq!(count(&cleared, "held"), 0);
        assert_eq!(count(&cleared, "holding any report"), 0);
        assert!(cleared[2].starts_with("more"));
    }
}
