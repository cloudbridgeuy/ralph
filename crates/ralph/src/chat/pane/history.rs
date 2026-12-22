use super::input::Input;
use ralph_core::chat_pane::{Recall, Swap, Vertical};

fn apply(swap: Swap, input: &mut Input) -> bool {
    match swap {
        Swap::Keep => false,
        Swap::Put(draft) => {
            input.replace_history(draft.as_str());
            true
        }
        Swap::Restore(text) => {
            input.replace_history(&text);
            true
        }
        Swap::Clear => {
            input.replace_history("");
            true
        }
    }
}

pub(super) fn up(recall: &mut Recall, input: &mut Input) -> bool {
    let row = input.view().cursor().0;
    if let Vertical::Move(_) = Vertical::up(row) {
        input.move_line(true);
        return false;
    }
    let cursor = input.view().cursor();
    let (last_row, last_col) = (cursor.0, cursor.1);
    let at_end = last_row + 1 == input.view().lines().len()
        && input.view().lines()[last_row].chars().count() == last_col;
    let swap = if at_end && !input.text().is_empty() {
        recall.up_at_end(input.text(), row)
    } else {
        recall.up(input.text(), row)
    };
    apply(swap, input)
}

pub(super) fn down(recall: &mut Recall, input: &mut Input) -> bool {
    let row = input.view().cursor().0;
    let last = input.view().lines().len().saturating_sub(1);
    if let Some(Vertical::Move(_)) = Vertical::down(row, last) {
        input.move_line(false);
        return false;
    }
    apply(recall.down(row, last), input)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::chat::pane::input::Input;
    use ralph_core::chat_edit_mode::EditMode;

    fn input(text: &str) -> Input {
        let mut input = Input::new(EditMode::Emacs);
        input.reset(text);
        input
    }

    #[test]
    fn up_on_the_first_row_puts_the_last_sent_draft_in_the_textarea() {
        let mut recall = Recall::new(vec!["first".into(), "second".into()]);
        let mut area = input("typed");
        assert!(up(&mut recall, &mut area));
        assert_eq!(area.text(), "second");
        assert!(down(&mut recall, &mut area));
        assert_eq!(area.text(), "typed");
    }

    #[test]
    fn up_in_a_later_row_is_left_to_the_textarea() {
        let mut recall = Recall::new(vec!["first".into()]);
        let mut area = input("a\nb");
        assert!(!up(&mut recall, &mut area));
        assert_eq!(area.text(), "a\nb");
    }
}
