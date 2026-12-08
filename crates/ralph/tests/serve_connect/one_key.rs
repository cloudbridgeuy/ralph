use super::*;

const ANSWER: &str = "/answer w1 r1 allow_once";

impl Fixture {
    fn block(&self, worker: &str, request: &str) {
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

    fn blocked_client(&self, workers: &[(&str, &str)]) -> (Reaped, Pty) {
        let (child, pty) = self.attach();
        for (id, request) in workers {
            self.block(id, request);
            self.shows(&pty, &format!("{id} blocked: Bash ls request {request}"));
        }
        (child, pty)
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

#[test]
fn y_pre_fills_the_answer_and_enter_delivers_it() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.blocked_client(&[("w1", "r1")]);
    fixture.key_shows(&pty, "y\r", ANSWER);
    fixture.press(&pty, "\r");
    let answer = json!({"request_id": "r1", "option_id": "allow_once"});
    assert_eq!(fixture.answered(), answer);
    fixture.shows(&pty, "Answered the permission request of worker w1.");
}

#[test]
fn y_with_several_requests_starts_no_turn() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.blocked_client(&[("w1", "r1"), ("w2", "r2")]);
    fixture.key_shows(&pty, "y\r", "/answer w2 r2 allow_once");
    fixture.key_shows(&pty, "", ANSWER);
}

#[test]
fn y_after_the_request_is_settled_starts_no_turn() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.blocked_client(&[("w1", "r1")]);
    fs::remove_file(fixture.store().join("blocked/w1")).expect("settle");
    fixture.shows(&pty, "w1 permission settled");
    fixture.key_shows(&pty, "y\r", "the request of w1 is settled, not sent");
    fixture.press(&pty, "y\r");
    fixture.turns_hold("y\"}");
}

#[test]
fn a_queued_y_stays_text() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.blocked_client(&[("w1", "r1")]);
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
