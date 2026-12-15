use super::closed_at_start::{LocalChat, RESUMED};
use super::*;
use ralph_core::schedule::Task;
use ralph_server::schedule_store::ScheduleStore;

const ARM: &str = "Arm it? [y/n]";
const DROP: &str = "This deletes its folder and cannot be undone. [y/n]";
const MERGE: &str = "into main? 1 curator call, up to 3 [y/n]";
const PUSHED: &str = "PUSHED-ZK9Q";

fn propose(root: &Path) {
    let task: Task = serde_json::from_value(json!({
        "id": "backup", "kind": "command", "command": "true", "follow_up": null,
        "at": "2099-01-01T00:00:00Z", "timeout_secs": null, "status": "proposed", "late": false
    }))
    .expect("task");
    ScheduleStore::new(root.join("store/schedule"))
        .save(&task)
        .expect("save task");
}

fn open_thread() -> Value {
    json!({"name": "auth", "base": 0, "created": "2026-01-01T00:00:00Z"})
}

fn at_prompt() -> LocalChat {
    let chat = LocalChat::start_with(open_thread(), |root| {
        let row = json!({"id": 0, "role": "user", "text": "talk", "time": "2026-01-01T00:00:00Z"});
        fs::write(root.join("store/threads/t7/log.jsonl"), format!("{row}\n")).expect("log");
    });
    wait_until("the prompt", &chat.root, || {
        chat.pty.prompts().then_some(())
    });
    chat
}

fn asks(chat: &LocalChat, question: &str, times: usize) {
    wait_until(&format!("{question:?} {times} times"), &chat.root, || {
        (chat.screen().matches(question).count() == times).then_some(())
    });
}

fn keeps(chat: &LocalChat, question: &str, after_answer: &str) {
    asks(chat, question, 1);
    chat.release_codex();
    wait_until("the notice", &chat.root, || {
        chat.screen().contains(RESUMED).then_some(())
    });
    let end = Instant::now() + Duration::from_secs(3);
    let kept = || {
        let screen = chat.screen();
        let (_, below) = screen.rsplit_once(RESUMED)?;
        below.contains(question).then_some(())
    };
    while kept().is_none() && Instant::now() < end {
        sleep(POLL);
    }
    let bytes = chat.pty.output.lock().expect("output").clone();
    let raw = String::from_utf8_lossy(&bytes).into_owned();
    let from = raw.find(question).unwrap_or_default();
    assert!(
        kept().is_some(),
        "the notice erased the question: {:?}",
        &raw[from..]
    );
    chat.press("n\r");
    chat.shows_after(question, after_answer);
}

fn asks_again(chat: &LocalChat, question: &str, after_answer: &str) {
    asks(chat, question, 1);
    chat.press("\r");
    asks(chat, question, 2);
    chat.press("n\r");
    chat.shows_after(question, after_answer);
}

#[test]
fn a_notice_keeps_the_schedule_question_at_startup() {
    let chat = LocalChat::start_with(open_thread(), propose);
    keeps(&chat, ARM, "Cancelled backup.");
    assert_eq!(
        chat.screen().matches("Scheduled command backup:").count(),
        1
    );
}

#[test]
fn a_notice_keeps_the_schedule_question_after_a_turn() {
    let chat = at_prompt();
    propose(&chat.root);
    chat.press("hello\r");
    keeps(&chat, ARM, "Cancelled backup.");
}

#[test]
fn a_notice_keeps_the_local_drop_question() {
    let chat = at_prompt();
    chat.press("/thread drop auth\r");
    keeps(&chat, DROP, "drop cancelled.");
}

#[test]
fn a_notice_keeps_the_local_merge_question() {
    let chat = at_prompt();
    chat.press("/thread merge auth\r");
    keeps(&chat, MERGE, "merge cancelled.");
}

#[test]
fn a_bare_enter_at_the_schedule_question_asks_again() {
    let chat = LocalChat::start_with(open_thread(), propose);
    asks_again(&chat, ARM, "Cancelled backup.");
}

#[test]
fn a_bare_enter_at_the_local_drop_question_asks_again() {
    let chat = at_prompt();
    chat.press("/thread drop auth\r");
    asks_again(&chat, DROP, "drop cancelled.");
}

#[test]
fn a_bare_enter_at_the_local_merge_question_asks_again() {
    let chat = at_prompt();
    chat.press("/thread merge auth\r");
    asks_again(&chat, MERGE, "merge cancelled.");
}

fn push_waits_for_the_answer(fixture: &Fixture, pty: &Pty, question: &str, answered: &str) {
    let (_other, seen) = fixture.attach();
    fixture.report(&fixture.store(), "w2", PUSHED);
    fixture.wait_for("the push on the other client", |f| {
        f.screen(&seen.output).contains(PUSHED).then_some(())
    });
    let screen = fixture.screen(&pty.output);
    let (_, below) = screen.rsplit_once(question).expect("question");
    assert_eq!(below.trim(), "", "{screen}");
    pty.keys().write_all(b"n\r").expect("answer");
    fixture.wait_for("the push after the answer", |f| {
        let screen = f.screen(&pty.output);
        let (_, below) = screen.rsplit_once(question)?;
        (below.contains(answered) && below.contains(PUSHED)).then_some(())
    });
}

#[test]
fn a_push_waits_for_the_close_question_over_connect() {
    let mut fixture = Fixture::start();
    fixture.talk_in_a_thread();
    let (_child, pty) = fixture.attach();
    fixture.enter(&pty, "/thread switch auth", "attached to");
    fixture.enter(&pty, "/thread close", MERGE);
    push_waits_for_the_answer(&fixture, &pty, MERGE, "kept auth");
}

#[test]
fn a_push_waits_for_the_drop_question_over_connect() {
    let mut fixture = Fixture::start();
    fixture.talk_in_a_thread();
    let (_child, pty) = fixture.attach();
    fixture.enter(&pty, "/thread drop auth", DROP);
    push_waits_for_the_answer(&fixture, &pty, DROP, "cancelled, nothing sent");
}

#[test]
fn a_push_waits_for_the_merge_question_over_connect() {
    let mut fixture = Fixture::start();
    fixture.talk_in_a_thread();
    let (_child, pty) = fixture.attach();
    fixture.enter(&pty, "/thread merge auth", MERGE);
    push_waits_for_the_answer(&fixture, &pty, MERGE, "cancelled, nothing sent");
}

#[test]
fn a_push_waits_for_the_schedule_question_of_a_hold_over_connect() {
    let fixture = Fixture::start();
    propose(fixture.root());
    let (_child, pty) = fixture.attach();
    fixture.enter(&pty, "/hold w1", "holding for w1");
    fixture.report(&fixture.store(), "w1", "FIRST-REPORT");
    fixture.wait_for("the question", |f| {
        f.screen(&pty.output).contains(ARM).then_some(())
    });
    push_waits_for_the_answer(&fixture, &pty, ARM, "Cancelled backup.");
}

#[test]
fn a_bare_enter_at_a_thread_question_over_connect_cancels() {
    let mut fixture = Fixture::start();
    fixture.talk_in_a_thread();
    for (line, question) in [("/thread drop auth", DROP), ("/thread merge auth", MERGE)] {
        let (_child, pty) = fixture.attach();
        fixture.enter(&pty, line, question);
        pty.keys().write_all(b"\r").expect("bare enter");
        fixture.shows(&pty, "cancelled, nothing sent");
    }
    assert_eq!(threads(&fixture).len(), 1);
    assert!(!fixture.merged());
}

#[test]
fn a_bare_enter_at_the_schedule_question_of_a_hold_over_connect_asks_again() {
    let fixture = Fixture::start();
    propose(fixture.root());
    let (_child, pty) = fixture.attach();
    fixture.enter(&pty, "/hold w1", "holding for w1");
    fixture.report(&fixture.store(), "w1", "FIRST-REPORT");
    fixture.shows(&pty, ARM);
    pty.keys().write_all(b"\r").expect("bare enter");
    fixture.wait_for("the second question", |f| {
        (f.screen(&pty.output).matches(ARM).count() == 2).then_some(())
    });
    fixture.enter(&pty, "n", "Cancelled backup.");
}

fn a_lost_serve_waits_for_the_answer(fixture: &mut Fixture, pty: &Pty, question: &str) {
    fixture.serve.stop();
    pty.keys().write_all(b"n\r").expect("answer");
    let below = fixture.wait_for("output after the answer", |f| {
        let screen = f.screen(&pty.output);
        let (_, below) = screen.rsplit_once(question)?;
        let (_, after) = below.split_once('\n')?;
        (!after.trim().is_empty()).then(|| below.to_string())
    });
    assert!(below.trim_start().starts_with("n\r\n"), "{below:?}");
}

#[test]
fn a_lost_serve_keeps_the_drop_question_over_connect() {
    let mut fixture = Fixture::start();
    fixture.talk_in_a_thread();
    let (_child, pty) = fixture.attach();
    fixture.enter(&pty, "/thread drop auth", DROP);
    a_lost_serve_waits_for_the_answer(&mut fixture, &pty, DROP);
}

#[test]
fn a_lost_serve_keeps_the_schedule_question_of_a_hold_over_connect() {
    let mut fixture = Fixture::start();
    propose(fixture.root());
    let (_child, pty) = fixture.attach();
    fixture.enter(&pty, "/hold w1", "holding for w1");
    fixture.report(&fixture.store(), "w1", "FIRST-REPORT");
    fixture.wait_for("the question", |f| {
        f.screen(&pty.output).contains(ARM).then_some(())
    });
    a_lost_serve_waits_for_the_answer(&mut fixture, &pty, ARM);
}

#[test]
fn a_half_typed_yes_hidden_by_a_notice_is_not_an_answer() {
    let chat = at_prompt();
    chat.press("/thread drop auth\r");
    asks(&chat, DROP, 1);
    chat.press("y");
    chat.release_codex();
    asks(&chat, DROP, 2);
    chat.press("\r");
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end && chat.screen().matches(DROP).count() < 3 {
        sleep(POLL);
    }
    let screen = chat.screen();
    assert!(
        !screen.contains("dropped thread"),
        "the hidden y still counted: {screen:?}"
    );
    assert_eq!(screen.matches(DROP).count(), 3, "{screen:?}");
    chat.press("y\r");
    chat.shows_after(DROP, "dropped thread auth");
}
