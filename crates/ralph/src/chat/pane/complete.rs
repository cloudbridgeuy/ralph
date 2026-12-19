use super::draw::lines_area;
use crate::chat::editor::ChatCompleter;
use ralph_core::chat_pane::{tab, Choice, Event, Tab, ToastLine};
use ratatui_textarea::{CursorMove, TextArea};

pub(super) fn complete(input: &mut TextArea<'static>, completer: &ChatCompleter) -> Option<Event> {
    let cursor = input.cursor();
    let (row, column) = (cursor.0, cursor.1);
    let text = input.lines().get(row)?.clone();
    let pos = text
        .char_indices()
        .nth(column)
        .map_or(text.len(), |(at, _)| at);
    let choices: Vec<Choice> = match completer.suggest(&text, pos) {
        Ok(found) => found
            .into_iter()
            .map(|suggestion| Choice {
                start: suggestion.span.start,
                end: suggestion.span.end,
                text: suggestion.value,
                space: suggestion.append_whitespace,
            })
            .collect(),
        Err(error) => return ToastLine::first_line(&error).map(Event::Changed),
    };
    match tab(&text, &choices) {
        Tab::Nothing => None,
        Tab::Insert { line, at } => {
            let column = line[..at].chars().count();
            let mut lines = input.lines().to_vec();
            lines[row] = line;
            *input = lines_area(lines);
            input.move_cursor(CursorMove::Jump(
                u16::try_from(row).unwrap_or(u16::MAX),
                u16::try_from(column).unwrap_or(u16::MAX),
            ));
            None
        }
        Tab::List(names) => ToastLine::first_line(&names.join("  ")).map(Event::Changed),
    }
}
