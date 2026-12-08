use super::editing::SETTLE;
use super::*;

const NEXT: &str = "push origin main";
const EARLY: &str = "early-zq";
const STOPPED: &str = "send-it STOPPED";

impl Fixture {
    fn hold_from(&self, keys: &str) -> (Reaped, Pty) {
        let (child, pty) = self.attach();
        self.press(&pty, &format!("/hold w1{keys}"));
        self.shows(&pty, "holding for w1");
        sleep(SETTLE);
        self.report(&self.store(), "w1", "NEXTSTEP");
        (child, pty)
    }

    fn run_from(&self, keys: &str) -> (Reaped, Pty) {
        self.plan("step");
        let (child, pty) = self.attach();
        self.enter(&pty, "/send-it status", "to approve");
        self.press(&pty, &format!("/send-it go{keys}"));
        (child, pty)
    }

    fn is_filled(&self, pty: &Pty, end: &str, fill: &str) {
        self.wait_for(&format!("the prompt filled with {fill:?}"), |f| {
            let screen = f.screen(&pty.output);
            let (_, after) = screen.rsplit_once(end)?;
            after.contains(&format!("\n{fill}")).then_some(())
        });
        sleep(SETTLE * 2);
    }

    fn sends(&self, pty: &Pty, turns: usize, text: &str) {
        assert_eq!(self.turn_count(), turns, "{}", self.read("turns.log"));
        self.press(pty, "\r");
        self.turns_hold(text);
        assert_eq!(self.turn_count(), turns + 1);
    }
}

#[test]
fn a_second_enter_on_a_hold_does_not_send_the_next_step() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.hold_from("\r\r");
    fixture.is_filled(&pty, REPLY, NEXT);
    fixture.sends(&pty, 1, "\"push origin main\"");
}

#[test]
fn a_second_enter_on_a_run_does_not_start_it_again() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.run_from("\r\r");
    fixture.is_filled(&pty, STOPPED, "/send-it go");
    assert_eq!(fixture.turn_count(), 4, "{}", fixture.read("turns.log"));
    fixture.press(&pty, "\r");
    fixture.wait_for("the run again", |f| (f.turn_count() > 4).then_some(()));
}

#[test]
fn a_second_enter_on_a_message_does_not_send_the_next_step() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.attach();
    fixture.press(&pty, "NEXTSTEP\r\r");
    fixture.is_filled(&pty, REPLY, NEXT);
    fixture.sends(&pty, 1, "\"push origin main\"");
}

#[test]
fn a_line_typed_behind_a_hold_comes_back_unsent() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.hold_from("\rearly-zq\r");
    fixture.is_filled(&pty, REPLY, EARLY);
    fixture.sends(&pty, 1, "\"early-zq\"");
}

#[test]
fn a_line_typed_during_a_hold_comes_back_unsent() {
    for keys in ["early-zq", "early-zq\r"] {
        let fixture = Fixture::start();
        let (_child, pty) = fixture.hold_then_type(keys, "NEXTSTEP");
        fixture.is_filled(&pty, REPLY, EARLY);
        fixture.sends(&pty, 1, "\"early-zq\"");
    }
}

#[test]
fn a_line_typed_during_a_run_comes_back_unsent() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.run_then_type("HOLDTURN", "early-zq\r");
    fixture.is_filled(&pty, STOPPED, EARLY);
    fixture.sends(&pty, 4, "\\nearly-zq\"");
}

#[test]
fn one_enter_sends_the_next_step_of_a_hold() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.hold_then_type("", "NEXTSTEP");
    fixture.is_filled(&pty, REPLY, NEXT);
    fixture.sends(&pty, 1, "\"push origin main\"");
}

#[test]
fn a_hold_with_a_line_typed_in_it_still_ends_on_a_signal() {
    for signal in ["-TERM", "-HUP"] {
        let fixture = Fixture::start();
        let (mut child, pty) = fixture.hold_then_type("early-zq\r", "NEXTSTEP");
        fixture.shows(&pty, REPLY);
        let pid = child.0.id().to_string();
        let sent = Command::new("kill").args([signal, &pid]).status();
        assert!(sent.expect("kill").success());
        let end = Instant::now() + DEADLINE;
        while child.0.try_wait().expect("wait").is_none() {
            assert!(Instant::now() < end, "still attached after {signal}");
            sleep(POLL);
        }
        assert_eq!(fixture.turn_count(), 1);
    }
}
