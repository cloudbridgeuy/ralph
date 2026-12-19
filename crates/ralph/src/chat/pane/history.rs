use ralph_core::chat_pane::{Recall, Swap};
use ratatui_textarea::{CursorMove, TextArea, WrapMode};

fn apply(swap: Swap, input: &mut TextArea<'static>) -> bool {
    let text = match swap {
        Swap::Keep => return false,
        Swap::Put(draft) => draft.as_str().to_string(),
        Swap::Clear => String::new(),
    };
    *input = TextArea::from(text.lines().map(String::from).collect::<Vec<_>>());
    input.set_wrap_mode(WrapMode::WordOrGlyph);
    input.move_cursor(CursorMove::Bottom);
    input.move_cursor(CursorMove::End);
    true
}

pub(super) fn up(recall: &mut Recall, input: &mut TextArea<'static>) -> bool {
    let swap = recall.up(&input.lines().join("\n"), input.cursor().0);
    apply(swap, input)
}

pub(super) fn down(recall: &mut Recall, input: &mut TextArea<'static>) -> bool {
    let last_row = input.lines().len().saturating_sub(1);
    let swap = recall.down(input.cursor().0, last_row);
    apply(swap, input)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(text: &str) -> TextArea<'static> {
        TextArea::from(text.lines().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn up_on_the_first_row_puts_the_last_sent_draft_in_the_textarea() {
        let mut recall = Recall::new(vec!["first".into(), "second".into()]);
        let mut area = input("typed");
        assert!(up(&mut recall, &mut area));
        assert_eq!(area.lines(), ["second"]);
        assert!(down(&mut recall, &mut area));
        assert_eq!(area.lines(), ["typed"]);
    }

    #[test]
    fn up_in_a_later_row_is_left_to_the_textarea() {
        let mut recall = Recall::new(vec!["first".into()]);
        let mut area = input("a\nb");
        area.move_cursor(CursorMove::Bottom);
        assert!(!up(&mut recall, &mut area));
        assert_eq!(area.lines(), ["a", "b"]);
    }
}
