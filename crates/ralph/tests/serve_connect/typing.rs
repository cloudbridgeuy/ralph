use super::editing::SETTLE;
use super::hold::sigint;
use super::*;

const WAITING: &str = "A question is waiting. It shows when you leave this line.";

impl Fixture {
    fn held_turn(&self, line: &str) -> (Reaped, Pty) {
        let (child, pty) = self.attach();
        self.press(&pty, &format!("{line}\r"));
        self.turns_hold(line);
        (child, pty)
    }

    fn turns_hold(&self, text: &str) {
        self.wait_for(&format!("a turn with {text:?}"), |f| {
            f.read("turns.log").contains(text).then_some(())
        });
    }

    fn draft(&self, pty: &Pty, text: &str) {
        self.type_keys(pty, text);
        self.shows(pty, text);
        self.wait_for("the queue editor", |_| pty.prompts().then_some(()));
    }

    fn queue_line(&self, pty: &Pty, text: &str, marker: &str) {
        self.draft(pty, text);
        self.type_keys(pty, "\r");
        self.shows(pty, marker);
    }

    fn type_keys(&self, pty: &Pty, keys: &str) {
        pty.keys().write_all(keys.as_bytes()).expect("type keys");
    }

    fn release(&self) {
        fs::write(self.root().join("release"), "").expect("release");
    }

    fn restart_serve(&mut self) {
        self.serve.0.kill().expect("kill serve");
        self.serve.0.wait().expect("reap serve");
        self.release();
        let store = self.store().to_string_lossy().into_owned();
        let mut serve = command(self.root(), &["serve", "--store", &store]);
        serve.stdout(Stdio::null()).stderr(Stdio::null());
        self.serve = Reaped(serve.spawn().expect("spawn serve"));
    }

    fn turn_count(&self) -> usize {
        self.read("turns.log").lines().count()
    }

    fn deny(&self, pty: &Pty) {
        self.type_keys(pty, "n\r");
        self.wait_for("the answer", |f| {
            f.read("received.log").contains("deny").then_some(())
        });
    }

    fn line_is_at_the_prompt(&self, pty: &Pty) {
        self.press(pty, "-kept");
        assert!(!self.read("turns.log").contains("queued-zq"));
        self.enter(pty, "", REPLY);
        let turns = self.read("turns.log");
        assert!(turns.contains("queued-zq-kept"), "{turns}");
        assert_eq!(turns.matches("queued-zq").count(), 1, "{turns}");
    }
}

#[test]
fn a_line_typed_during_a_turn_is_sent_once_when_it_ends() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN");
    fixture.queue_line(&pty, "queued-zq", "queued 1");
    assert_eq!(fixture.turn_count(), 1);
    fixture.release();
    fixture.turns_hold("queued-zq");
    fixture.press(&pty, "last-zq\r");
    fixture.turns_hold("last-zq");
    let turns = fixture.read("turns.log");
    assert_eq!(turns.matches("queued-zq").count(), 1, "{turns}");
    assert_eq!(fixture.turn_count(), 3, "{turns}");
}

#[test]
fn two_queued_lines_are_one_turn() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN");
    fixture.queue_line(&pty, "one-zq", "queued 1");
    fixture.queue_line(&pty, "two-zq", "queued 2");
    fixture.release();
    fixture.turns_hold("one-zq\\n\\ntwo-zq");
    assert_eq!(fixture.turn_count(), 2);
}

#[test]
fn a_queued_command_is_not_joined_into_a_turn() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN");
    fixture.queue_line(&pty, "one-zq", "queued 1");
    fixture.queue_line(&pty, "/nudge w1", "queued 2");
    fixture.release();
    fixture.shows(&pty, "/nudge w1 is not served over --connect");
    let turns = fixture.read("turns.log");
    assert!(!turns.contains("nudge"), "{turns}");
    assert_eq!(fixture.turn_count(), 2);
}

#[test]
fn ctrl_c_returns_the_queued_line_to_the_prompt() {
    let fixture = Fixture::start();
    let (child, pty) = fixture.held_turn("HOLDTURN");
    fixture.queue_line(&pty, "queued-zq", "queued 1");
    sigint(&child);
    fixture.press(&pty, "");
    fixture.release();
    fixture.line_is_at_the_prompt(&pty);
}

#[test]
fn a_connection_lost_during_the_turn_returns_the_queued_line() {
    let mut fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN");
    fixture.queue_line(&pty, "queued-zq", "queued 1");
    fixture.restart_serve();
    fixture.shows(&pty, "reply lost, not sent again");
    fixture.line_is_at_the_prompt(&pty);
    assert_eq!(fixture.turn_count(), 2);
}

#[test]
fn a_line_queued_for_a_thread_never_goes_to_another_one() {
    let mut fixture = Fixture::start();
    fixture.talk_in_a_thread();
    let (_child, pty) = fixture.held_turn("HOLDTURN");
    fixture.queue_line(&pty, "/thread switch auth", "queued 1");
    fixture.queue_line(&pty, "queued-zq", "queued 2");
    fixture.release();
    fixture.shows(&pty, "attached to");
    fixture.line_is_at_the_prompt(&pty);
}

#[test]
fn queued_text_does_not_answer_a_permission_prompt() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN ASKTURN");
    fixture.queue_line(&pty, "y", "queued 1");
    fixture.draft(&pty, "draft-zq");
    fixture.release();
    fixture.shows(&pty, WAITING);
    fixture.type_keys(&pty, "\r");
    fixture.shows(&pty, "Allow? [y]es once");
    sleep(SETTLE);
    assert_eq!(fixture.read("received.log"), "");
    fixture.deny(&pty);
    fixture.turns_hold("y\\n\\ndraft-zq");
    assert_eq!(fixture.turn_count(), 2);
}

#[test]
fn a_question_waits_until_the_person_leaves_the_line() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN ASKTURN");
    fixture.draft(&pty, "use option ");
    fixture.release();
    fixture.shows(&pty, WAITING);
    sleep(SETTLE);
    assert!(!fixture.screen(&pty.output).contains("Allow?"));
    fixture.queue_line(&pty, "a", "queued 1");
    fixture.shows(&pty, "Allow? [y]es once");
    sleep(SETTLE);
    assert_eq!(fixture.read("received.log"), "");
    assert_eq!(fixture.turn_count(), 1);
    fixture.deny(&pty);
    fixture.turns_hold("use option a");
    let turns = fixture.read("turns.log");
    assert_eq!(turns.matches("use option a").count(), 1, "{turns}");
    assert_eq!(fixture.turn_count(), 2, "{turns}");
}

#[test]
fn ctrl_c_while_a_question_waits_cancels_the_turn_unasked() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN ASKTURN");
    fixture.queue_line(&pty, "queued-zq", "queued 1");
    fixture.draft(&pty, "draft-zq");
    fixture.release();
    fixture.shows(&pty, WAITING);
    fixture.type_keys(&pty, "\x03");
    fixture.press(&pty, "\x03");
    sleep(SETTLE);
    fixture.press(&pty, "-kept");
    fixture.shows(&pty, "queued-zq-kept");
    assert!(!fixture.screen(&pty.output).contains("Allow?"));
    assert!(!fixture.read("received.log").contains("allow"));
    assert_eq!(fixture.turn_count(), 1);
}

#[test]
fn a_connection_lost_while_a_question_waits_returns_the_line() {
    let mut fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN ASKTURN");
    fixture.draft(&pty, "queued-zq");
    fixture.release();
    fixture.shows(&pty, WAITING);
    fixture.restart_serve();
    fixture.type_keys(&pty, "\r");
    fixture.shows(&pty, "Allow? [y]es once");
    fixture.type_keys(&pty, "n\r");
    fixture.shows(&pty, "reply lost, not sent again");
    fixture.press(&pty, "-kept\r");
    fixture.turns_hold("queued-zq-kept");
    assert_eq!(fixture.turn_count(), 2);
}

#[test]
fn a_read_only_command_runs_during_the_turn() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN");
    fixture.queue_line(&pty, "/workers", "No live workers.");
    fixture.queue_line(&pty, "/help", "print this help");
    fixture.release();
    fixture.enter(&pty, "last-zq", REPLY);
    assert_eq!(fixture.turn_count(), 2);
}

#[test]
fn a_busy_refusal_returns_the_queued_line() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.held_turn("HOLDTURN");
    let (_other_child, other) = fixture.attach();
    fixture.draft(&pty, "queued-zq");
    fixture.release();
    fixture.press(&other, "");
    fs::remove_file(fixture.root().join("release")).expect("hold again");
    fixture.press(&other, "HOLDTURN other-zq\r");
    fixture.turns_hold("other-zq");
    fixture.type_keys(&pty, "\r");
    fixture.shows(&pty, "main is busy");
    fixture.release();
    fixture.press(&other, "");
    fixture.line_is_at_the_prompt(&pty);
}

#[test]
fn a_stopped_client_saves_the_queued_line() {
    let fixture = Fixture::start();
    let (mut child, pty) = fixture.held_turn("HOLDTURN");
    fixture.queue_line(&pty, "queued-zq", "queued 1");
    fixture.draft(&pty, "draft-zq");
    child.stop();
    fixture.shows(&pty, "2 queued messages not sent; saved to history.");
    let history = fixture.read("store/history.txt");
    assert!(history.ends_with("queued-zq\ndraft-zq\n"), "{history}");
    assert_eq!(fixture.turn_count(), 1);
}
