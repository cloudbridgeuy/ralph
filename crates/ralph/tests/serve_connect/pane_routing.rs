use super::*;

const CTRL_C: &str = "\x03";
const CTRL_G: &str = "\x07";
const ALLOW: &str = "Allow? [y]es once";
const MERGE: &str = "into main? 1 curator call";
const ARM: &str = "Arm it? [y/n]";
const PENDING: &str = "y/n + Enter · ?";
const PERMISSION_READY: &str = "y/n/a + Enter · ?";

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
        ("/stage", "Stage: empty"),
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
    fixture.press(&prompt, &format!("draft-zq {CTRL_G}"));
    fixture.shows(&prompt, "EDITED-BY-STUB");
    fixture.press(&prompt, CTRL_C);
    fixture.press(&prompt, "/workers\r");
    fixture.shows(&output, "No live workers.");
    fixture.lacks(&output, "EDITED-BY-STUB");
}

#[test]
fn a_permission_question_shows_in_full_in_the_output_pane_and_as_a_hint_in_the_prompt_pane() {
    let fixture = Fixture::start();
    let ((_p, prompt), (_o, output)) = fixture.panes("perm-zq");
    prompt.keys().write_all(b"ASKTURN\r").expect("turn");
    fixture.turn_starts("ASKTURN");
    fixture.shows(&output, ALLOW);
    fixture.wait_for("permission ready", |f| {
        let screen = f.visible(&prompt.output);
        (screen.contains(ALLOW) && screen.contains(PERMISSION_READY)).then_some(())
    });
    prompt.keys().write_all(b"n\r").expect("answer");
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
    prompt
        .keys()
        .write_all(b"/thread merge side-zq\r")
        .expect("merge");
    fixture.shows(&output, MERGE);
    fixture.wait_for("merge ready", |f| {
        let screen = f.visible(&prompt.output);
        (screen.contains(MERGE) && screen.contains(PENDING)).then_some(())
    });
    prompt.keys().write_all(b"n\r").expect("answer");
    fixture.shows(&prompt, "cancelled, nothing sent");
}

#[test]
fn a_send_it_question_shows_in_full_in_the_output_pane_and_as_a_hint_in_the_prompt_pane() {
    let fixture = Fixture::start();
    fixture.plan("plain-step-zq");
    fixture.propose("p1");
    let ((_p, prompt), (_o, output)) = fixture.panes("run-zq");
    prompt
        .keys()
        .write_all(b"/send-it status\r")
        .expect("status");
    fixture.shows(&output, "to approve");
    prompt.keys().write_all(b"/send-it go\r").expect("send");
    fixture.shows(&output, ARM);
    fixture.wait_for("question ready", |f| {
        let screen = f.visible(&prompt.output);
        (screen.contains(ARM) && screen.contains(PENDING)).then_some(())
    });
    prompt.keys().write_all(b"n\r").expect("answer");
    fixture.shows(&output, "answered: n");
}

#[test]
fn with_no_output_pane_the_prompt_pane_shows_the_question_and_the_result_in_full() {
    let fixture = Fixture::start();
    let (_p, prompt) = fixture.prompt_pane(&["--pair", "alone-zq"]);
    prompt.keys().write_all(b"/workers\r").expect("workers");
    fixture.shows(&prompt, "No live workers.");
    fixture.open_thread(&prompt, "solo-zq");
    prompt
        .keys()
        .write_all(b"/thread merge solo-zq\r")
        .expect("merge");
    fixture.shows(&prompt, MERGE);
    fixture.wait_for("ready", |f| {
        f.visible(&prompt.output).contains(PENDING).then_some(())
    });
    prompt.keys().write_all(b"n\r").expect("answer");
    fixture.shows(&prompt, "cancelled, nothing sent");
}

#[test]
fn answering_in_the_prompt_pane_clears_the_hint_and_the_output_pane_shows_the_answer() {
    let fixture = Fixture::start();
    let ((_p, prompt), (_o, output)) = fixture.panes("echo-zq");
    fixture.open_thread(&prompt, "echo-side-zq");
    prompt
        .keys()
        .write_all(b"/thread merge echo-side-zq\r")
        .expect("merge");
    fixture.wait_for("ready", |f| {
        f.visible(&prompt.output).contains(PENDING).then_some(())
    });
    prompt.keys().write_all(b"n\r").expect("answer");
    fixture.shows(&output, "answered: n");
    fixture.wait_for("the hint to be cleared", |f| {
        (!f.visible(&prompt.output).contains(PENDING)).then_some(())
    });
}

impl Fixture {
    fn merge_asked(&self, prompt: &Pty, output: &Pty, thread: &str) {
        self.open_thread(prompt, thread);
        prompt
            .keys()
            .write_all(format!("/thread merge {thread}\r").as_bytes())
            .expect("merge");
        self.shows(output, MERGE);
        self.wait_for("ready", |f| {
            f.visible(&prompt.output).contains(PENDING).then_some(())
        });
    }
}

#[test]
fn an_output_pane_that_joins_while_a_question_waits_shows_the_question_in_full() {
    let fixture = Fixture::start();
    let ((_p, prompt), (_o, output)) = fixture.panes("late-zq");
    fixture.merge_asked(&prompt, &output, "late-side-zq");
    let (_l, late) = fixture.output_pane("late-zq");
    fixture.shows(&late, MERGE);
    prompt.keys().write_all(b"n\r").expect("answer");
    fixture.shows(&late, "answered: n");
}

#[test]
fn an_output_pane_that_drops_and_rejoins_while_a_question_waits_shows_it_again_once() {
    let mut fixture = Fixture::start();
    let (_p, prompt) = fixture.prompt_pane(&["--pair", "rejoin-zq"]);
    let ((_o, output), relay) = fixture.by_relay("out.sock", |f| f.output_pane("rejoin-zq"));
    fixture.merge_asked(&prompt, &output, "rejoin-side-zq");
    relay.cut();
    fixture.shows(&output, "reconnected");
    fixture.wait_for("the question again", |f| {
        (f.count(&output, MERGE) == 2).then_some(())
    });
    prompt.keys().write_all(b"n\r").expect("answer");
    fixture.shows(&output, "answered: n");
    assert_eq!(fixture.count(&output, MERGE), 2);
}

#[test]
fn an_output_pane_that_joins_after_the_answer_does_not_show_the_question() {
    let fixture = Fixture::start();
    let ((_p, prompt), (_o, output)) = fixture.panes("after-zq");
    fixture.merge_asked(&prompt, &output, "after-side-zq");
    prompt.keys().write_all(b"n\r").expect("answer");
    fixture.shows(&output, "answered: n");
    fixture.shows(&prompt, "cancelled, nothing sent");
    let (_l, late) = fixture.output_pane("after-zq");
    prompt.keys().write_all(b"/workers\r").expect("workers");
    fixture.shows(&late, "No live workers.");
    fixture.lacks(&late, MERGE);
}

#[test]
fn a_question_mark_reprints_the_question_in_the_prompt_pane() {
    let fixture = Fixture::start();
    let ((_p, prompt), (_o, output)) = fixture.panes("again-zq");
    fixture.merge_asked(&prompt, &output, "again-side-zq");
    prompt.keys().write_all(b"\x1b").expect("close");
    fixture.wait_for("question closed", |f| {
        (!f.visible(&prompt.output).contains(MERGE)).then_some(())
    });
    prompt.keys().write_all(b"?").expect("reprint");
    fixture.wait_for("question reopened", |f| {
        let screen = f.visible(&prompt.output);
        (screen.contains(MERGE) && screen.contains(PENDING)).then_some(())
    });
    prompt.keys().write_all(b"n\r").expect("answer");
    fixture.shows(&prompt, "cancelled, nothing sent");
}

#[test]
fn a_question_mark_reprints_a_permission_question_in_the_prompt_pane() {
    let fixture = Fixture::start();
    let ((_p, prompt), (_o, output)) = fixture.panes("perm-again-zq");
    prompt.keys().write_all(b"ASKTURN\r").expect("turn");
    fixture.turn_starts("ASKTURN");
    fixture.shows(&output, ALLOW);
    fixture.wait_for("permission ready", |f| {
        f.visible(&prompt.output)
            .contains(PERMISSION_READY)
            .then_some(())
    });
    prompt.keys().write_all(b"\x1b").expect("close");
    fixture.wait_for("question closed", |f| {
        (!f.visible(&prompt.output).contains(ALLOW)).then_some(())
    });
    prompt.keys().write_all(b"?").expect("reprint");
    fixture.wait_for("question reopened", |f| {
        let screen = f.visible(&prompt.output);
        (screen.contains(ALLOW) && screen.contains(PERMISSION_READY)).then_some(())
    });
    prompt.keys().write_all(b"n\r").expect("answer");
    fixture.wait_for("the answer to reach the turn", |f| {
        f.read("received.log").contains("deny").then_some(())
    });
}

#[test]
fn thread_ls_typed_in_the_prompt_pane_prints_in_the_output_pane() {
    let fixture = Fixture::start();
    let ((_p, prompt), (_o, output)) = fixture.panes("ls-zq");
    fixture.open_thread(&prompt, "ls-side-zq");
    fixture.press(&prompt, "/thread ls\r");
    fixture.shows(&output, "ls-side-zq");
    fixture.shows(&output, "NAME");
    fixture.lacks(&prompt, "NAME");
}

#[test]
fn a_mid_turn_command_in_the_pane_is_sent_without_waiting_for_the_turn() {
    let fixture = Fixture::start();
    let (_p, prompt) = fixture.pane_holds_a_turn("mid-zq");
    fixture.press(&prompt, "/workers\r");
    fixture.shows(&prompt, "No live workers");
    assert_eq!(fixture.turn_count(), 1);
    fixture.lacks(&prompt, "queued 1");
    fixture.release();
    fixture.turn_ends();
}
