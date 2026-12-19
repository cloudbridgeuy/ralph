use super::*;
use std::time::{Duration, Instant};

fn line(text: &str) -> ToastLine {
    ToastLine::first_line(text).unwrap()
}

fn toast(text: &str, attention: Attention, shown_at: Instant) -> Toast {
    Toast {
        line: line(text),
        attention,
        shown_at,
    }
}

fn texts(toasts: &Toasts) -> Vec<&str> {
    toasts.as_slice().iter().map(|t| t.line.as_str()).collect()
}

#[test]
fn a_toast_line_keeps_only_the_first_line_of_a_notice() {
    assert_eq!(
        line("worker done\nGUZ-1 merged\nnext").as_str(),
        "worker done"
    );
    assert_eq!(line("\n  \n  second  \nthird").as_str(), "second");
}

#[test]
fn text_without_a_visible_line_is_no_toast() {
    assert_eq!(ToastLine::first_line(""), None);
    assert_eq!(ToastLine::first_line(" \n\t\n"), None);
}

#[test]
fn a_toast_is_recut_to_the_new_width_after_a_resize() {
    let toast = line("GUZ-2169 worker reported done");
    assert_eq!(toast.fit(80), "GUZ-2169 worker reported done");
    assert_eq!(toast.fit(8), "GUZ-2169");
    assert_eq!(toast.fit(0), "");
    assert_eq!(line("日本語テキスト").fit(5), "日本");
}

#[test]
fn at_most_three_toasts_show_at_once() {
    let now = Instant::now();
    let mut toasts = Toasts::default();
    for text in ["a", "b", "c", "d"] {
        toasts.push(toast(text, Attention::Passing, now));
    }
    assert_eq!(texts(&toasts), ["b", "c", "d"]);
}

#[test]
fn only_passing_toasts_expire_after_ten_seconds() {
    let now = Instant::now();
    let mut toasts = Toasts::default();
    toasts.push(toast("old", Attention::Passing, now));
    toasts.push(toast("sticky", Attention::Sticky, now));
    toasts.push(toast(
        "new",
        Attention::Passing,
        now + Duration::from_secs(6),
    ));
    assert!(!toasts.expire(now + Duration::from_secs(9)));
    assert!(toasts.expire(now + Duration::from_secs(10)));
    assert_eq!(texts(&toasts), ["sticky", "new"]);
}

#[test]
fn dismiss_removes_the_newest_passing_toast() {
    let now = Instant::now();
    let mut toasts = Toasts::default();
    toasts.push(toast("a", Attention::Passing, now));
    toasts.push(toast("b", Attention::Sticky, now));
    assert!(toasts.dismiss_newest());
    assert_eq!(texts(&toasts), ["b"]);
    assert!(!toasts.dismiss_newest());
}

#[test]
fn clearing_sticky_keeps_the_passing_toasts() {
    let now = Instant::now();
    let mut toasts = Toasts::default();
    toasts.push(toast("a", Attention::Passing, now));
    toasts.push(toast("b", Attention::Sticky, now));
    toasts.clear_sticky();
    assert_eq!(texts(&toasts), ["a"]);
}

#[test]
fn the_pane_log_drops_its_oldest_entry_at_the_cap() {
    let mut log = PaneLog::default();
    for at in 0..=LOG_CAP {
        log.push(at);
    }
    assert_eq!(log.iter().count(), LOG_CAP);
    assert_eq!(log.iter().next(), Some(&1));
}
