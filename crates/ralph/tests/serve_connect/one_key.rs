use super::*;

const ANSWER: &str = "/answer w1 r1 allow_once";

impl Fixture {
    pub(super) fn block(&self, worker: &str, request: &str) {
        let options =
            ["allow_once", "deny"].map(|id| json!({"optionId": id, "name": id, "kind": id}));
        let content = json!({
            "request_id": request, "tool": "Bash", "summary": "ls", "options": options
        });
        for (dir, text) in [("blocked", content.to_string()), ("agy", String::new())] {
            let dir = self.store().join(dir);
            fs::create_dir_all(&dir).expect("worker dir");
            fs::write(dir.join(worker), text).expect("worker file");
        }
    }

    fn key_shows(&self, pty: &Pty, keys: &str, text: &str) {
        self.press(pty, keys);
        self.wait_for(&format!("{text:?} or a turn"), |f| {
            let shown = f.screen(&pty.output).contains(text);
            (shown || f.turn_count() > 0).then_some(())
        });
        assert_eq!(self.turn_count(), 0, "{}", self.read("turns.log"));
    }

    fn answered(&self) -> Value {
        let path = self.store().join("agy-answer/w1");
        let answer = self.wait_for("the answer", |_| fs::read_to_string(&path).ok());
        fs::remove_file(&path).expect("take the answer");
        assert_eq!(self.turn_count(), 0, "{}", self.read("turns.log"));
        serde_json::from_str(&answer).expect("answer")
    }
}

fn blocked_client(workers: &[(&str, &str)]) -> (Fixture, Reaped, Pty) {
    let fixture = Fixture::start();
    let (child, pty) = fixture.attach();
    for (id, request) in workers {
        fixture.block(id, request);
        fixture.shows(&pty, &format!("Permission ({id} \u{b7} Bash): ls"));
    }
    (fixture, child, pty)
}

#[test]
fn y_answers_directly_without_prefill() {
    let (fixture, _child, pty) = blocked_client(&[("w1", "r1")]);
    fixture.press(&pty, "y\r");
    let answer = json!({"request_id": "r1", "option_id": "allow_once"});
    assert_eq!(fixture.answered(), answer);
    fixture.shows(&pty, "Answered the permission request of worker w1.");
    assert!(!fixture.screen(&pty.output).contains(ANSWER));
}

#[test]
fn remote_chat_ask_answers_on_single_keystroke_without_enter() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.attach();
    fixture.press(&pty, "ASKTURN\r");
    fixture.shows(&pty, "Allow? [y]es once");
    pty.keys().write_all(b"y").expect("single y key");
    fixture.shows(&pty, "Allowed once.");
    fixture.wait_for("allow response", |f| {
        f.read("received.log")
            .contains("\"behavior\":\"allow\"")
            .then_some(())
    });
}

#[test]
fn y_with_several_requests_starts_no_turn() {
    let (fixture, _child, pty) = blocked_client(&[("w1", "r1"), ("w2", "r2")]);
    fixture.key_shows(&pty, "y\r", "/answer w2 r2 allow_once");
    fixture.key_shows(&pty, "", ANSWER);
}

#[test]
fn y_after_the_request_is_settled_starts_no_turn() {
    let (fixture, _child, pty) = blocked_client(&[("w2", "r2"), ("w1", "r1")]);
    for worker in ["w2", "w1"] {
        fs::remove_file(fixture.store().join("blocked").join(worker)).expect("settle");
        fixture.shows(&pty, &format!("{worker} permission settled"));
    }
    fixture.key_shows(&pty, "y\r", "the request of w1 is settled, not sent");
    fixture.press(&pty, "y\r");
    fixture.turns_hold("y\"}");
}

#[test]
fn a_queued_y_stays_text() {
    let (fixture, _child, pty) = blocked_client(&[("w1", "r1")]);
    fixture.press(&pty, "HOLDTURN\r");
    fixture.turns_hold("HOLDTURN");
    pty.keys().write_all(b"y").expect("draft");
    fixture.press(&pty, "\r");
    fixture.shows(&pty, "queued 1");
    fs::write(fixture.root().join("release"), "").expect("release");
    fixture.turns_hold("y\"}");
}

#[test]
fn y_with_no_request_goes_to_the_model() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.attach();
    fixture.press(&pty, "y\r");
    fixture.turns_hold("y\"}");
}

#[test]
fn remote_chat_ask_persisting_a_confirms_with_single_key() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.attach();
    fixture.press(&pty, "ASKTURN\r");
    fixture.shows(&pty, "Allow? [y]es once");
    pty.keys().write_all(b"a").expect("single a key");
    fixture.shows(&pty, "Always allow writes? [a/y] confirm");
    pty.keys().write_all(b"y").expect("confirm y");
    fixture.shows(&pty, "Always allowing writes");
    fixture.wait_for("allow response", |f| {
        f.read("received.log")
            .contains("\"behavior\":\"allow\"")
            .then_some(())
    });
}

#[test]
fn stashed_draft_survives_direct_one_key_answer() {
    let (fixture, _child, pty) = blocked_client(&[("w1", "r1")]);
    fixture.press(&pty, "stashed-zq\x11");
    fixture.press(&pty, "y\r");
    assert_eq!(fixture.answered()["request_id"], "r1");
    fixture.shows(&pty, "Answered the permission request");
    fixture.press(&pty, "\r");
    fixture.turns_hold("stashed-zq");
}
