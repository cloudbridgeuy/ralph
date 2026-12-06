use super::*;
use crate::worker::pending_turn_marker;

const TRIGGERS: [Trigger; 3] = [Trigger::User, Trigger::SendIt, Trigger::Worker];

fn cut(trigger: Trigger, line: &str, log_len: usize) -> Leftover {
    Leftover::Known(CutTurn {
        trigger,
        lines: vec![line.to_string()],
        log_len,
    })
}

fn note() -> (Role, String) {
    (Role::User, notice_record(NOTE))
}

fn log(rows: &[(Role, String)]) -> Vec<Entry> {
    rows.iter()
        .map(|(role, text)| Entry {
            role: *role,
            at: "2026-01-01T00:00:00Z".to_string(),
            text: text.clone(),
            corrupt: false,
        })
        .collect()
}

#[test]
fn a_cut_turn_adds_the_line_and_the_note() {
    let rows = cut_off_rows(&cut(Trigger::User, "hi", 0), &[]);
    assert_eq!(rows, [(Role::User, "hi".to_string()), note()]);
}

#[test]
fn a_cut_turn_ignores_the_rows_before_it() {
    let earlier = log(&[
        (Role::User, "hi".to_string()),
        (Role::Assistant, "hello".to_string()),
        note(),
    ]);
    let rows = cut_off_rows(&cut(Trigger::User, "hi", 3), &earlier);
    assert_eq!(rows, [(Role::User, "hi".to_string()), note()]);
}

#[test]
fn a_cut_turn_with_its_line_in_the_log_adds_only_the_note() {
    let logged = log(&[(Role::User, "hi".to_string())]);
    let rows = cut_off_rows(&cut(Trigger::User, "hi", 0), &logged);
    assert_eq!(rows, [note()]);
}

#[test]
fn a_cut_send_it_turn_adds_one_user_line_and_the_note() {
    let rows = cut_off_rows(&cut(Trigger::SendIt, "step 1", 0), &[]);
    assert_eq!(rows, [(Role::User, "step 1".to_string()), note()]);
}

#[test]
fn a_cut_worker_turn_adds_only_the_note() {
    let logged = log(&[(Role::Worker, "report".to_string())]);
    let rows = cut_off_rows(&cut(Trigger::Worker, "report", 0), &logged);
    assert_eq!(rows, [note()]);
}

#[test]
fn a_logged_reply_adds_nothing() {
    for trigger in TRIGGERS {
        let mut rows = trigger_entries(trigger, &["hi".to_string()]);
        rows.push((Role::Assistant, "hello".to_string()));
        assert_eq!(cut_off_rows(&cut(trigger, "hi", 0), &log(&rows)), []);
    }
}

#[test]
fn a_second_settle_adds_nothing() {
    let known = TRIGGERS.map(|trigger| cut(trigger, "hi", 0));
    for left in known.into_iter().chain([Leftover::MarkerOnly]) {
        let logged = log(&[(Role::User, "hi".to_string()), note()]);
        assert_eq!(cut_off_rows(&left, &logged), []);
    }
}

#[test]
fn a_stored_turn_reads_back_with_the_trigger_of_its_marker() {
    for trigger in TRIGGERS {
        let turn = CutTurn {
            trigger,
            lines: vec!["two\nlines".to_string()],
            log_len: 7,
        };
        let stored = encode_cut_turn(&turn).unwrap();
        let left = parse_leftover(pending_turn_marker(trigger), stored.as_bytes());
        assert_eq!(left, Leftover::Known(turn));
        assert_eq!(parse_leftover("", stored.as_bytes()), Leftover::None);
        assert_eq!(parse_leftover("junk", stored.as_bytes()), Leftover::None);
    }
}
