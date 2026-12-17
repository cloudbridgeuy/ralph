use super::editing::SETTLE;
use super::*;

const CTRL_C: &str = "\x03";
const CTRL_G: &str = "\x07";
const ALLOW: &str = "Allow? [y]es once";
const MERGE: &str = "into main? 1 curator call";
const ARM: &str = "Arm it? [y/n]";
const PENDING: &str = "answer pending: y/n";
const CLEAR_LINE: &str = "\x1b[2K";

impl Fixture {
    fn panes(&self, pair: &str) -> ((Reaped, Pty), (Reaped, Pty)) {
        let prompt = self.prompt_pane(&["--pair", pair]);
        let output = self.output_pane(pair);
        (prompt, output)
    }

    fn lacks(&self, pty: &Pty, text: &str) {
        let screen = self.screen(&pty.output);
        assert!(!screen.contains(text), "{text:?} in: {screen}");
    }

    fn raw_after(&self, pty: &Pty, mark: &str) -> String {
        let bytes = pty.output.lock().map(|bytes| bytes.clone());
        let raw = String::from_utf8_lossy(&bytes.unwrap_or_default()).into_owned();
        raw.rsplit_once(mark)
            .map(|(_, after)| after.to_string())
            .unwrap_or_default()
    }

    fn open_thread(&self, pty: &Pty, name: &str) {
        self.press(pty, &format!("/thread open {name} --new\r"));
        self.shows(pty, &format!("thread {name} is open"));
    }
}

#[test]
fn results_of_reading_commands_show_in_the_output_pane_and_not_the_prompt_pane() {
    let fixture = Fixture::start();
    let config = fixture.root().join("config/config.toml");
    fs::write(&config, "[chat]\nname = \"served-name-zq\"\n").expect("config");
    let ((_p, prompt), (_o, output)) = fixture.panes("read-zq");
    for (line, result) in [
        ("/workers", "No live workers."),
        ("/help", "Topics: /help <command>"),
        ("/config", "served-name-zq"),
        ("/stage", "stage"),
    ] {
        fixture.press(&prompt, &format!("{line}\r"));
        fixture.shows(&output, result);
        fixture.lacks(&prompt, result);
    }
}

#[test]
fn a_reading_command_typed_during_a_turn_shows_its_result_in_the_output_pane() {
    let fixture = Fixture::start();
    let (_p, prompt) = fixture.pane_holds_a_turn("busy-read-zq");
    let (_o, output) = fixture.output_pane("busy-read-zq");
    fixture.press(&prompt, "/workers\r");
    fixture.shows(&output, "No live workers.");
    fixture.lacks(&prompt, "No live workers.");
    fixture.release();
    fixture.turn_ends();
}

#[test]
fn tab_completion_and_the_draft_editor_stay_in_the_prompt_pane() {
    let fixture = Fixture::start_with("[chat]\neditor = [\"edit-draft\"]\n");
    fixture.script("edit-draft", "printf EDITED-BY-STUB >> \"$1\"");
    let ((_p, prompt), (_o, output)) = fixture.panes("keys-zq");
    fixture.press(&prompt, "/threa\t");
    fixture.shows(&prompt, "/THREAD");
    fixture.press(&prompt, CTRL_C);
    fixture.press(&prompt, &format!("draft-zq {CTRL_G}"));
    fixture.shows(&prompt, "EDITED-BY-STUB");
    fixture.press(&prompt, CTRL_C);
    fixture.press(&prompt, "/workers\r");
    fixture.shows(&output, "No live workers.");
    fixture.lacks(&output, "/THREAD");
    fixture.lacks(&output, "EDITED-BY-STUB");
}

#[test]
fn a_permission_question_shows_in_full_in_the_output_pane_and_as_a_hint_in_the_prompt_pane() {
    let fixture = Fixture::start();
    let ((_p, prompt), (_o, output)) = fixture.panes("perm-zq");
    fixture.press(&prompt, "ASKTURN\r");
    fixture.turn_starts("ASKTURN");
    fixture.shows(&output, ALLOW);
    fixture.shows(&prompt, "answer pending: y/n/a");
    fixture.lacks(&prompt, ALLOW);
    sleep(SETTLE);
    prompt.keys().write_all(b"n").expect("answer");
    fixture.wait_for("the answer to reach the turn", |f| {
        f.read("received.log").contains("deny").then_some(())
    });
    fixture.shows(&output, "answered: n");
}

#[test]
fn a_merge_question_shows_in_full_in_the_output_pane_and_as_a_hint_in_the_prompt_pane() {
    let fixture = Fixture::start();
    let ((_p, prompt), (_o, output)) = fixture.panes("merge-zq");
    fixture.open_thread(&prompt, "side-zq");
    fixture.press(&prompt, "/thread merge side-zq\r");
    fixture.shows(&output, MERGE);
    fixture.shows(&prompt, PENDING);
    fixture.lacks(&prompt, MERGE);
    prompt.keys().write_all(b"n\r").expect("answer");
    fixture.shows(&prompt, "cancelled, nothing sent");
}

#[test]
fn a_send_it_question_shows_in_full_in_the_output_pane_and_as_a_hint_in_the_prompt_pane() {
    let fixture = Fixture::start();
    fixture.plan("plain-step-zq");
    fixture.propose("p1");
    let ((_p, prompt), (_o, output)) = fixture.panes("run-zq");
    fixture.press(&prompt, "/send-it status\r");
    fixture.shows(&output, "to approve");
    fixture.press(&prompt, "/send-it go\r");
    fixture.shows(&output, ARM);
    fixture.shows(&prompt, PENDING);
    fixture.lacks(&prompt, ARM);
    sleep(SETTLE);
    prompt.keys().write_all(b"n\r").expect("answer");
    fixture.shows(&output, "answered: n");
}

#[test]
fn with_no_output_pane_the_prompt_pane_shows_the_question_and_the_result_in_full() {
    let fixture = Fixture::start();
    let (_p, prompt) = fixture.prompt_pane(&["--pair", "alone-zq"]);
    fixture.press(&prompt, "/workers\r");
    fixture.shows(&prompt, "No live workers.");
    fixture.open_thread(&prompt, "solo-zq");
    fixture.press(&prompt, "/thread merge solo-zq\r");
    fixture.shows(&prompt, MERGE);
    fixture.lacks(&prompt, "answer pending");
    prompt.keys().write_all(b"n\r").expect("answer");
    fixture.shows(&prompt, "cancelled, nothing sent");
}

#[test]
fn answering_in_the_prompt_pane_clears_the_hint_and_the_output_pane_shows_the_answer() {
    let fixture = Fixture::start();
    let ((_p, prompt), (_o, output)) = fixture.panes("echo-zq");
    fixture.open_thread(&prompt, "echo-side-zq");
    fixture.press(&prompt, "/thread merge echo-side-zq\r");
    fixture.shows(&prompt, PENDING);
    prompt.keys().write_all(b"n\r").expect("answer");
    fixture.shows(&output, "answered: n");
    fixture.wait_for("the hint to be cleared", |f| {
        f.raw_after(&prompt, PENDING)
            .contains(CLEAR_LINE)
            .then_some(())
    });
}
