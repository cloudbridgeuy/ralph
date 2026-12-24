use super::input::Input;
use crate::chat::editor::ChatCompleter;
use ralph_core::chat_pane::{tab, Choice, Event, Tab, ToastLine};

pub(super) fn complete(input: &mut Input, completer: &ChatCompleter) -> Option<Event> {
    let cursor = input.view().cursor();
    let (row, column) = (cursor.0, cursor.1);
    let text = input.view().lines().get(row)?.clone();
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
        Err(error) => return ToastLine::first_line(&error).map(Event::Passing),
    };
    match tab(&text, &choices) {
        Tab::Nothing => None,
        Tab::Insert { line, at } => {
            input.replace_line(row, &line, at);
            None
        }
        Tab::List(names) => ToastLine::first_line(&names.join("  ")).map(Event::Passing),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::editor::completion_test_completer;
    use ralph_core::chat_edit_mode::EditMode;
    use std::sync::{Arc, Mutex};

    #[test]
    fn pane_tab_inserts_open_then_the_live_worker() {
        let state = Arc::new(Mutex::new("ONE-1"));
        let completer = completion_test_completer(Arc::clone(&state));
        let mut input = Input::new(EditMode::Emacs);
        input.reset("/op");
        complete(&mut input, &completer);
        assert_eq!(input.text(), "/open ");
        complete(&mut input, &completer);
        assert_eq!(input.text(), "/open ONE-1");
        input.reset("/open ONE-1 ");
        complete(&mut input, &completer);
        assert_eq!(input.text(), "/open ONE-1 ");
        *state.lock().unwrap() = "TWO-2";
        input.reset("/open TWO");
        complete(&mut input, &completer);
        assert_eq!(input.text(), "/open TWO-2");
    }
}
