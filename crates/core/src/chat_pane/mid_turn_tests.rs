use super::*;
use crate::chat_status::{route_input, EmptySubmit, Route};
use crate::chat_switch::SwitchRequest;
use crate::chat_thread::ThreadRef;
use std::collections::BTreeSet;

fn route(line: &str) -> Route {
    route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new())
}

fn side() -> ThreadRef {
    ThreadRef::parse("side").unwrap()
}

#[test]
fn a_switch_typed_during_a_turn_is_steered_at_once() {
    assert_eq!(
        mid_turn(&route("/thread switch side"), None, None),
        MidTurn::Steer(SwitchRequest::Thread(side()))
    );
    assert_eq!(
        mid_turn(&route("/thread main"), Some(&side()), None),
        MidTurn::Steer(SwitchRequest::Main)
    );
}

#[test]
fn a_switch_that_creates_a_thread_waits_for_the_turn() {
    assert_eq!(
        mid_turn(&route("/thread switch fresh --auto-drop"), None, None),
        MidTurn::Queue
    );
}

#[test]
fn a_command_waits_only_when_it_touches_the_busy_session() {
    let add = route("/stage add owed x");
    assert_eq!(mid_turn(&add, Some(&side()), None), MidTurn::Serve);
    assert_eq!(mid_turn(&add, None, Some(&side())), MidTurn::Serve);
    assert_eq!(mid_turn(&add, Some(&side()), Some(&side())), MidTurn::Queue);
    assert_eq!(mid_turn(&add, None, None), MidTurn::Queue);
    assert_eq!(mid_turn(&route("/workers"), None, None), MidTurn::Serve);
}

#[test]
fn stage_show_and_raw_are_shown_at_once() {
    assert_eq!(mid_turn(&route("/stage"), None, None), MidTurn::Show);
    assert_eq!(mid_turn(&route("/stage raw"), None, None), MidTurn::Show);
}

#[test]
fn a_message_or_turn_command_waits_for_the_turn() {
    for line in ["hello", "/hold", "/inbox"] {
        assert_eq!(
            mid_turn(&route(line), Some(&side()), None),
            MidTurn::Queue,
            "{line}"
        );
    }
}
