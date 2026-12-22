use super::input::Input;
use crate::chat::remote::pasted_text;
use ralph_core::chat_pane::{Event, ToastLine};
use ralph_core::serve_remote::RemotePath;
use std::io;

pub(super) fn paste(
    input: &mut Input,
    read: impl FnOnce() -> io::Result<Option<Vec<u8>>>,
    upload: impl FnOnce(&[u8]) -> Result<RemotePath, String>,
) -> Option<Event> {
    match pasted_text(read, upload, input.text()) {
        Ok(text) => {
            input.insert(&text);
            None
        }
        Err(error) => ToastLine::first_line(&error.to_string()).map(Event::Changed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::pane::input::Input;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ralph_core::chat_edit_mode::EditMode;
    use ralph_core::chat_pane::Recall;

    fn png() -> io::Result<Option<Vec<u8>>> {
        Ok(Some(vec![1, 2, 3]))
    }

    fn stored(_: &[u8]) -> Result<RemotePath, String> {
        RemotePath::parse("/r/a.png")
    }

    fn input(text: &str) -> Input {
        let mut input = Input::new(EditMode::Emacs);
        input.reset(text);
        input
    }

    fn toast(text: &str) -> Option<Event> {
        ToastLine::first_line(text).map(Event::Changed)
    }

    #[test]
    fn ctrl_v_with_an_image_inserts_the_numbered_placeholder_at_the_cursor() {
        let mut area = input("see  here");
        let mut recall = Recall::new(vec![]);
        for _ in 0..5 {
            area.key(
                KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
                &mut recall,
            );
        }
        assert_eq!(paste(&mut area, png, stored), None);
        assert_eq!(area.text(), "see [Image #1: /r/a.png] here");
    }

    #[test]
    fn second_image_paste_gets_number_two() {
        let mut area = input("");
        paste(&mut area, png, stored);
        paste(&mut area, png, stored);
        assert_eq!(area.text(), "[Image #1: /r/a.png][Image #2: /r/a.png]");
    }

    #[test]
    fn a_failed_image_paste_becomes_a_toast_and_keeps_the_draft() {
        let mut area = input("keep me");
        let failed = paste(&mut area, png, |_| Err("disk full".to_string()));
        assert_eq!(failed, toast("Image paste failed: disk full"));
        let unreadable = paste(&mut area, || Err(io::Error::other("no pasteboard")), stored);
        assert_eq!(unreadable, toast("Image paste failed: no pasteboard"));
        assert_eq!(area.text(), "keep me");
    }

    #[test]
    fn ctrl_v_with_no_image_says_so_and_keeps_the_draft() {
        let mut area = input("keep me");
        let empty = paste(&mut area, || Ok(None), stored);
        assert_eq!(empty, toast("No image on the clipboard."));
        assert_eq!(area.text(), "keep me");
    }
}
