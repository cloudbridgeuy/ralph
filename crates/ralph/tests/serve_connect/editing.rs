use super::hold::held_start;
use super::*;

pub(super) const SETTLE: Duration = Duration::from_millis(400);
const ESC: &str = "\x1b";
const CTRL_G: &str = "\x07";
const CTRL_O: &str = "\x0f";
const CTRL_Q: &str = "\x11";
const CTRL_V: &str = "\x16";
const UP: &str = "\x1b[A";

impl Fixture {
    pub(super) fn press(&self, pty: &Pty, keys: &str) {
        self.wait_for("the prompt", |_| pty.prompts().then_some(()));
        sleep(SETTLE);
        pty.keys().write_all(keys.as_bytes()).expect("press keys");
    }

    pub(super) fn shows(&self, pty: &Pty, text: &str) {
        let end = Instant::now() + DEADLINE;
        loop {
            let screen = self.screen(&pty.output);
            if screen.contains(text) {
                return;
            }
            assert!(
                Instant::now() < end,
                "timed out waiting for {text:?} on the screen\n--- screen\n{screen}\n{}",
                dump(self.root())
            );
            sleep(POLL);
        }
    }

    pub(super) fn script(&self, name: &str, body: &str) {
        let path = self.root().join("bin").join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("script");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("script mode");
    }

    fn turn_holds(&self, text: &str) -> bool {
        self.read("turns.log").contains(text)
    }
}

#[test]
fn the_connect_prompt_recalls_a_line_from_an_earlier_session() {
    let mut fixture = Fixture::start();
    fixture.client(&[("recall-me-zq", REPLY)]);
    fixture.client(&[(UP, REPLY)]);
    let turns = fixture.read("turns.log");
    assert_eq!(turns.matches("recall-me-zq").count(), 2, "{turns}");
}

#[test]
fn the_history_follows_the_attached_thread() {
    let mut fixture = Fixture::start();
    fixture.talk_in_a_thread();
    let id = threads(&fixture).remove(0);
    let side = fixture.read(&format!("store/threads/{id}/history.txt"));
    assert_eq!(side, "talk about auth\n");
    let main = fixture.read("store/history.txt");
    assert!(main.ends_with("/thread switch auth\n"), "{main}");
}

#[test]
fn the_connect_prompt_obeys_the_configured_edit_mode() {
    let fixture = Fixture::start_with("[chat]\nedit_mode = \"vi\"\n");
    let (_child, pty) = fixture.attach_as("xterm-256color");
    fixture.shows(&pty, "INSERT");
    fixture.press(&pty, "XQUACK");
    fixture.press(&pty, ESC);
    fixture.shows(&pty, "NORMAL");
    fixture.enter(&pty, "0x", REPLY);
    assert!(fixture.turn_holds("QUACK"));
    assert!(!fixture.turn_holds("XQUACK"));
}

#[test]
fn esc_esc_clears_the_connect_prompt() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.attach();
    for keys in ["junk", ESC, ESC] {
        fixture.press(&pty, keys);
        sleep(SETTLE);
    }
    fixture.enter(&pty, "clean", REPLY);
    assert!(!fixture.turn_holds("junk"), "{}", fixture.read("turns.log"));
}

#[test]
fn ctrl_g_opens_the_draft_in_the_clients_editor() {
    let fixture = Fixture::start_with("[chat]\neditor = [\"edit-draft\"]\n");
    fixture.script("edit-draft", "printf EDITED-BY-STUB >> \"$1\"");
    let (_child, pty) = fixture.attach();
    fixture.press(&pty, &format!("draft {CTRL_G}"));
    fixture.shows(&pty, "EDITED-BY-STUB");
    fixture.enter(&pty, "", REPLY);
    assert!(fixture.turn_holds("draft"));
    assert!(fixture.turn_holds("EDITED-BY-STUB"));
}

#[test]
fn ctrl_v_pastes_an_image_into_the_connect_prompt() {
    let fixture = Fixture::start();
    fixture.script(
        "osascript",
        r#"for out; do :; done; printf '\211PNG\r\n\032\n' > "$out""#,
    );
    let (_child, pty) = fixture.attach();
    fixture.press(&pty, CTRL_V);
    fixture.shows(&pty, "[Image #1");
    assert!(fixture.store().join("attachments").is_dir());
    assert_eq!(fixture.read("turns.log"), "");
}

#[test]
fn ctrl_q_stashes_the_draft_until_the_next_line_is_sent() {
    let fixture = Fixture::start();
    let (mut child, pty) = fixture.attach();
    fixture.press(&pty, &format!("stashed-zq{CTRL_Q}"));
    sleep(SETTLE);
    fixture.enter(&pty, "urgent", REPLY);
    assert!(fixture.turn_holds("urgent"));
    assert!(!fixture.turn_holds("stashed-zq"));
    fixture.enter(&pty, "", REPLY);
    assert!(fixture.turn_holds("stashed-zq"));
    fixture.press(&pty, &format!("kept-zq{CTRL_Q}"));
    sleep(SETTLE);
    fixture.press(&pty, "\x04");
    assert!(child.0.wait().expect("client").success());
    let history = fixture.read("store/history.txt");
    assert!(history.ends_with("kept-zq\n"), "{history}");
}

#[test]
fn ctrl_o_redoes_an_edit() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.attach();
    fixture.press(&pty, "redo-zq\x1a");
    fixture.enter(&pty, CTRL_O, REPLY);
    assert!(fixture.turn_holds("redo-zq"));
}

#[test]
fn tab_completes_a_hold_target_from_the_store() {
    let fixture = held_start("");
    let (_child, pty) = fixture.attach();
    fixture.press(&pty, "/hold schedule:w\t");
    fixture.shows(&pty, "schedule:w2");
    fixture.enter(&pty, "\r", "holding for schedule:w1");
    assert_eq!(fixture.read("turns.log"), "");
}

#[test]
fn a_sent_command_wears_the_sent_style() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.attach_as("xterm-256color");
    fixture.enter(&pty, "/help", "Topics: /help <command>");
    let raw = pty.output.lock().expect("output").clone();
    let raw = String::from_utf8_lossy(&raw).into_owned();
    assert!(raw.contains("\x1b[1;35m/help"), "{raw:?}");
}

#[test]
fn the_connect_prompt_wraps_at_the_configured_width() {
    let fixture = Fixture::start_with("[chat]\nwrap_width = 24\n");
    let (_child, pty) = fixture.attach();
    fixture.press(&pty, "alpha bravo charlie delta echo-zq");
    fixture.shows(&pty, "\ndelta echo-zq");
}

#[test]
fn a_connect_line_that_fits_the_wrap_width_stays_on_one_row() {
    let fixture = Fixture::start_with("[chat]\nwrap_width = 24\n");
    let (_child, pty) = fixture.attach();
    fixture.press(&pty, "  alpha bravo charlie x");
    fixture.shows(&pty, "  alpha bravo charlie x");
}

#[test]
fn a_wrapped_connect_row_keeps_the_line_indent() {
    let fixture = Fixture::start_with("[chat]\nwrap_width = 24\n");
    let (_child, pty) = fixture.attach();
    fixture.press(&pty, "  alpha bravo charlie delta");
    fixture.shows(&pty, "\n  delta");
}

#[test]
fn question_answers_stay_out_of_history() {
    let mut fixture = Fixture::start();
    fixture.client(&[
        ("/thread open auth --new", "thread auth is open"),
        ("/thread drop auth", "[y/n]"),
        ("n", "cancelled, nothing sent"),
    ]);
    assert_eq!(
        fixture.read("store/history.txt"),
        "/thread open auth --new\n/thread drop auth\n"
    );
}

#[test]
fn a_history_file_that_cannot_be_opened_does_not_end_the_client() {
    let mut fixture = Fixture::start();
    fs::create_dir(fixture.store().join("history.txt")).expect("block the history");
    let screen = fixture.client(&[("one", REPLY), ("two", REPLY)]);
    let warned = screen.matches("without saved history").count();
    assert_eq!(warned, 1, "{screen}");
    assert!(fixture.turn_holds("two"));
}

#[test]
fn an_idle_alert_keeps_a_half_typed_draft() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.attach();
    fixture.press(&pty, "half-");
    fixture.report(&fixture.store(), "w1", "FIRST-REPORT");
    fixture.wait_for("the draft below the alert", |f| {
        let screen = f.screen(&pty.output);
        let (_, after) = screen.split_once("FIRST-REPORT")?;
        after.contains("half-").then_some(())
    });
    fixture.enter(&pty, "typed", REPLY);
    assert!(fixture.turn_holds("half-typed"));
}

#[test]
fn an_idle_drop_reconnects_and_keeps_the_draft() {
    let mut fixture = Fixture::start();
    let (_child, pty) = fixture.attach();
    fixture.press(&pty, "half-");
    fixture.serve.stop();
    fixture.shows(&pty, "Reconnecting");
    let store = fixture.store();
    fixture.serve = Reaped(
        command(
            fixture.root(),
            &["serve", "--store", &store.to_string_lossy()],
        )
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn serve"),
    );
    fixture.shows(&pty, "reconnected");
    fixture.enter(&pty, "typed", REPLY);
    assert!(fixture.turn_holds("half-typed"));
}

#[test]
fn a_prefill_reaches_the_prompt() {
    let fixture = held_start("[chat]\nauto_hold = false\n");
    let (_child, pty) = fixture.attach();
    fixture.enter(&pty, "SUGGEST", REPLY);
    fixture.shows(&pty, "/hold schedule:w1");
    fixture.enter(&pty, "", "holding for schedule:w1");
}

#[test]
fn ctrl_c_clears_the_draft_and_stays_attached() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.attach();
    for _ in 0..2 {
        fixture.press(&pty, "junk\x03");
        sleep(SETTLE);
    }
    fixture.enter(&pty, "clean", REPLY);
    assert!(!fixture.turn_holds("junk"));
}
