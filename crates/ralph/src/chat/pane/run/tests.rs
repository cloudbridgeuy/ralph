use super::{fixed_input, route_input, EmptySubmit};
use std::collections::BTreeSet;

pub(super) struct TestResource<T>(pub(super) Option<T>);

impl<T> std::ops::Deref for TestResource<T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.0.as_ref().expect("test resource unexpectedly used")
    }
}

impl<T> std::ops::DerefMut for TestResource<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.0.as_mut().expect("test resource unexpectedly used")
    }
}

fn unhinted_question() -> (super::Shell, std::sync::mpsc::Receiver<super::Outbound>) {
    use super::*;
    use ralph_core::chat_edit_mode::EditMode;
    use ralph_core::chat_pair::QuestionKind;

    let (out, receiver) = channel();
    let mut shell = Shell {
        pane: Pane::new(Size {
            columns: 80,
            rows: 24,
        }),
        input: Input::new(EditMode::Emacs),
        recall: Recall::new(vec![]),
        awaiting_thread: false,
        screen: TestResource(None),
        setup: TestResource(None),
        boxed: Boxed::default(),
        cancel: None,
        turn_on: None,
        steered: false,
        watching: false,
        merging: None,
        queue: Queue::default(),
        outputs: None,
        question: None,
        out,
        stop: Arc::new(AtomicBool::new(false)),
    };
    shell.inbound(Inbound::Event(Event::Kept("permission question".into())));
    shell.inbound(Inbound::Ask {
        id: super::super::link::QuestionId(1),
        text: super::super::link::QuestionText::new("permission question"),
        kind: QuestionKind::YesNoAlways,
        hinted: false,
    });
    assert!(shell.pane.kept.is_open());
    shell.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(!shell.pane.kept.is_open());
    (shell, receiver)
}

#[test]
fn your_keeps_its_y() {
    use super::*;
    let (mut shell, receiver) = unhinted_question();
    for ch in "your".chars() {
        shell.key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
    }
    assert_eq!(shell.input.text(), "your");
    assert!(receiver.try_recv().is_err());
}

#[test]
fn buffered_and_pasted_y_never_approve() {
    use super::*;
    let (mut pasted, paste_receiver) = unhinted_question();
    paste_text(&mut pasted.input, &mut pasted.recall, "y");
    pasted.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let (mut typed, typed_receiver) = unhinted_question();
    typed.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    if typed.question.is_some() {
        typed.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }
    assert_eq!((pasted.input.text(), typed.input.text()), ("y", "y"));
    assert!(paste_receiver.try_recv().is_err());
    assert!(typed_receiver.try_recv().is_err());
}

#[test]
fn always_starts_fresh() {
    use super::*;
    use ralph_core::chat_pair::QuestionKind;
    let (mut shell, receiver) = unhinted_question();
    shell.answer(Some("a".into()));
    assert!(matches!(receiver.try_recv(), Ok(Outbound::Answer { .. })));
    shell.inbound(Inbound::Ask {
        id: super::super::link::QuestionId(2),
        text: super::super::link::QuestionText::new("confirm always"),
        kind: QuestionKind::YesNo,
        hinted: false,
    });
    shell.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    shell.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    shell.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(shell.input.text(), "y");
    assert!(receiver.try_recv().is_err());
}

#[test]
fn hidden_draw_and_resize_require_a_visible_frame() {
    use super::*;
    let (mut shell, receiver) = unhinted_question();
    shell.painted(false);
    shell.drained();
    shell.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    shell.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(shell.input.text(), "y");
    assert!(receiver.try_recv().is_err());
    shell.input.reset("");
    shell.painted(true);
    shell.drained();
    shell.apply(vec![Event::Resized(Size {
        columns: 44,
        rows: 30,
    })]);
    shell.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    shell.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(shell.input.text(), "y");
    assert!(receiver.try_recv().is_err());
}

#[test]
fn ready_typing_and_paste_preserve_drafts_in_both_modes() {
    use super::*;
    use ralph_core::chat_edit_mode::EditMode;
    for mode in [EditMode::Emacs, EditMode::Vi] {
        let (mut shell, receiver) = unhinted_question();
        shell.input = Input::new(mode);
        shell.painted(true);
        shell.drained();
        for ch in "your".chars() {
            shell.key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        shell.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(shell.input.text(), "your");
        assert!(receiver.try_recv().is_err());
        let (mut shell, receiver) = unhinted_question();
        shell.input = Input::new(mode);
        shell.painted(true);
        shell.drained();
        shell.pasted("y");
        shell.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(shell.input.text(), "y");
        assert!(receiver.try_recv().is_err());
    }
}

#[test]
fn review_keeps_draft_and_double_enter_does_not_submit() {
    use super::*;
    let (mut shell, receiver) = unhinted_question();
    shell.input.reset("draft");
    shell.painted(true);
    shell.drained();
    shell.key(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE));
    shell.painted(true);
    shell.drained();
    shell.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    assert!(receiver.try_recv().is_err());
    shell.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(
        matches!(receiver.try_recv(), Ok(Outbound::Answer { answer: Some(answer), .. }) if answer == "y")
    );
    shell.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(shell.input.text(), "draft");
    assert!(receiver.try_recv().is_err());
}

#[test]
fn repeat_scroll_and_help_cancel_a_selection() {
    use super::*;
    use crossterm::event::KeyEventKind;
    for interruption in [
        KeyEvent::new_with_kind(KeyCode::Char('y'), KeyModifiers::NONE, KeyEventKind::Repeat),
        KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE),
    ] {
        let (mut shell, receiver) = unhinted_question();
        shell.painted(true);
        shell.drained();
        shell.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        shell.key(interruption);
        shell.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(receiver.try_recv().is_err());
    }
}

#[test]
fn interrupt_clears_draft_before_declining() {
    use super::*;
    let (mut shell, receiver) = unhinted_question();
    shell.input.reset("draft");
    let interrupt = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    shell.key(interrupt);
    assert_eq!(shell.input.text(), "");
    assert!(receiver.try_recv().is_err());
    shell.key(interrupt);
    assert!(matches!(
        receiver.try_recv(),
        Ok(Outbound::Answer { answer: None, .. })
    ));
}

#[test]
fn hold_token_respects_activity_and_late_end_preserves_turn() {
    use super::*;
    let (mut shell, _) = unhinted_question();
    let ignored = CancelToken::default();
    shell.inbound(Inbound::HoldStarted(ignored.clone()));
    assert!(shell.cancel.is_none());
    shell.inbound(Inbound::Event(Event::Answered));
    assert!(matches!(shell.pane.activity, Activity::Idle));
    let hold = CancelToken::default();
    shell.inbound(Inbound::HoldStarted(hold.clone()));
    assert!(matches!(shell.pane.activity, Activity::Holding));
    shell.cancel.as_ref().expect("hold token").cancel();
    assert!(hold.is_cancelled());
    assert!(!ignored.is_cancelled());
    shell.inbound(Inbound::Event(Event::HoldEnded));
    assert!(shell.cancel.is_none());
    let turn = CancelToken::default();
    shell.inbound(Inbound::Turn {
        cancel: turn.clone(),
        queue: Queue::default(),
        on: None,
    });
    shell.inbound(Inbound::Event(Event::HoldEnded));
    shell.cancel.as_ref().expect("turn token").cancel();
    assert!(turn.is_cancelled());
    assert!(!ignored.is_cancelled());
}

#[test]
fn escape_keeps_the_unhinted_permission_hint() {
    use ralph_core::chat_pair::{pending_hint, QuestionKind};
    let (shell, _) = unhinted_question();
    assert_eq!(
        shell
            .pane
            .footer(&super::Status::default(), shell.input.mode()),
        pending_hint(QuestionKind::YesNoAlways)
    );
}

#[test]
fn unhinted_permission_hint_outlasts_the_passing_message() {
    use ralph_core::chat_pair::{pending_hint, QuestionKind};
    use ralph_core::chat_pane::{step, Event, PASSING_LIFETIME};
    use std::time::Instant;
    let (mut shell, _) = unhinted_question();
    let (pane, _) = step(
        shell.pane.clone(),
        Event::Tick,
        Instant::now() + PASSING_LIFETIME,
    );
    shell.pane = pane;
    assert_eq!(
        shell
            .pane
            .footer(&super::Status::default(), shell.input.mode()),
        pending_hint(QuestionKind::YesNoAlways)
    );
    shell.painted(true);
    shell.drained();
    shell.key(super::KeyEvent::new(
        super::KeyCode::Char('n'),
        super::KeyModifiers::NONE,
    ));
    shell.key(super::KeyEvent::new(
        super::KeyCode::Enter,
        super::KeyModifiers::NONE,
    ));
    assert_ne!(
        shell
            .pane
            .footer(&super::Status::default(), shell.input.mode()),
        pending_hint(QuestionKind::YesNoAlways)
    );
}

#[test]
fn unhinted_question_mark_reopens_without_sending_an_answer() {
    use ralph_core::chat_pair::QuestionKind;
    use ralph_core::chat_pane::Activity;
    use std::sync::mpsc::TryRecvError;
    let (mut shell, receiver) = unhinted_question();
    shell.key(super::KeyEvent::new(
        super::KeyCode::Char('?'),
        super::KeyModifiers::NONE,
    ));
    assert!(shell.pane.kept.is_open());
    assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));
    assert!(matches!(
        shell.pane.activity,
        Activity::Asking {
            kind: QuestionKind::YesNoAlways,
            ..
        }
    ));
}

#[test]
fn the_pane_puts_the_fix_in_its_input() {
    let input = |line| {
        let route = route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new());
        fixed_input(&route).map(|draft| draft.as_str().to_string())
    };
    assert_eq!(input("/threads ls"), Some("/thread ls".to_string()));
    assert_eq!(input("/thread ls"), None);
}

#[test]
fn resetting_input_replaces_the_draft() {
    let mut input = super::super::input::Input::new(ralph_core::chat_edit_mode::EditMode::Emacs);
    input.reset("/thread ls");
    assert_eq!(input.text(), "/thread ls");
}
