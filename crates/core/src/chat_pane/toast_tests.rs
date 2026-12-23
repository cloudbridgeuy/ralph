use super::*;
use crate::chat_edit_mode::PromptMode;
use crate::chat_status::priority_footer;

fn line(text: &str) -> ToastLine {
    ToastLine::first_line(text).unwrap()
}

#[test]
fn a_passing_line_keeps_only_the_first_line_of_a_notice() {
    assert_eq!(
        line("worker done\nGUZ-1 merged\nnext").as_str(),
        "worker done"
    );
    assert_eq!(line("\n  \n  second  \nthird").as_str(), "second");
}

#[test]
fn text_without_a_visible_line_is_no_passing_line() {
    assert_eq!(ToastLine::first_line(""), None);
    assert_eq!(ToastLine::first_line(" \n\t\n"), None);
}

#[test]
fn a_passing_line_is_recut_to_the_new_width_after_a_resize() {
    let text = line("GUZ-2169 worker reported done");
    assert_eq!(
        priority_footer(text.as_str(), 80, PromptMode::Emacs),
        text.as_str()
    );
    assert_eq!(
        priority_footer(text.as_str(), 8, PromptMode::Emacs),
        "GUZ-2169"
    );
    assert_eq!(priority_footer(text.as_str(), 0, PromptMode::Emacs), "");
    assert_eq!(
        priority_footer("日本語テキスト", 5, PromptMode::Emacs),
        "日本"
    );
}

#[test]
fn the_kept_list_drops_its_oldest_text_at_the_cap() {
    let mut kept = Kept::default();
    for at in 0..=100 {
        kept.push(at.to_string());
    }
    assert_eq!(kept.iter().count(), 100);
    assert_eq!(kept.iter().next(), Some("1"));
}
